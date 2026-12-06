use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use meshcore_rs::commands::Destination;
use meshcore_rs::events::{ChannelMessage, Contact, ContactMessage, EventPayload, EventType};
use meshcore_rs::MeshCore;

use crate::{config, log};
use crate::state::{AppState, ContactInfo, ReceivedMessage};

const BAUD_RATE: u32 = 115_200;
const DEFAULT_MAX_CHANNELS: u8 = 8;
const MAX_QUEUED_MESSAGES: usize = 50;
const APPSTART_ATTEMPTS: u32 = 2;

/// Drop any existing connection, then connect to `device`, refresh contacts
/// and subscribe to incoming messages. On success the device is saved as the
/// default for next startup. On failure `state.mc` stays `None` and the error
/// is recorded in `state.last_error` (and returned).
pub async fn connect_radio(state: &Arc<AppState>, device: &str) -> Result<(), String> {
    let _guard = state.connect_lock.lock().await;
    disconnect_radio(state).await;

    *state.device.lock().await = device.to_string();
    *state.last_error.lock().await = String::new();
    log(&format!("Connecting to MeshCore radio on {device}..."));

    // DTR/RTS assertion is handled inside meshcore-rs (dtr-fix fork):
    // pyserial-equivalent behavior, applied to the handle the protocol
    // actually uses.
    let mc = match MeshCore::serial(device, BAUD_RATE).await {
        Ok(mc) => Arc::new(mc),
        Err(e) => return Err(connect_failed(state, e.to_string()).await),
    };
    log("Port opened, waiting for radio...");

    // An open port is not a radio: a legacy COM1 or an unrelated USB serial
    // device opens fine but never answers. Only count the connection once
    // the radio has answered APPSTART and returned its contact list.
    if let Err(msg) = handshake(state, &mc, device).await {
        let _ = mc.disconnect().await;
        return Err(connect_failed(state, msg).await);
    }
    log("Connected successfully");

    let mut subs = Vec::new();
    {
        let state = state.clone();
        // Weak, not Arc: the dispatcher owns this callback, so a strong
        // reference back to the MeshCore would keep it alive forever.
        let mc_for_lookup = Arc::downgrade(&mc);
        subs.push(
            mc.subscribe(EventType::ContactMsgRecv, HashMap::new(), move |event| {
                if let EventPayload::ContactMessage(cm) = event.payload {
                    let state = state.clone();
                    let mc_for_lookup = mc_for_lookup.clone();
                    tokio::spawn(async move {
                        handle_contact_message(state, mc_for_lookup, cm).await
                    });
                }
            })
            .await,
        );
    }
    {
        let state = state.clone();
        subs.push(
            mc.subscribe(EventType::ChannelMsgRecv, HashMap::new(), move |event| {
                if let EventPayload::ChannelMessage(cm) = event.payload {
                    let state = state.clone();
                    tokio::spawn(async move { handle_channel_message(state, cm).await });
                }
            })
            .await,
        );
    }
    *state.subscriptions.lock().await = subs;

    mc.start_auto_message_fetching().await;
    log("Ready - listening for messages");

    *state.mc.lock().await = Some(mc);
    config::save_device(device);
    Ok(())
}

/// APPSTART (with one retry, since a radio that resets when the port opens can
/// miss the first command), optional device query, then the contact list.
async fn handshake(state: &Arc<AppState>, mc: &MeshCore, device: &str) -> Result<(), String> {
    let mut answered = false;
    for attempt in 1..=APPSTART_ATTEMPTS {
        match mc.commands().lock().await.send_appstart().await {
            Ok(_) => {
                answered = true;
                break;
            }
            Err(e) => log(&format!("APPSTART attempt {attempt}/{APPSTART_ATTEMPTS} failed: {e}")),
        }
    }
    if !answered {
        return Err(format!("No response from a MeshCore radio on {device}"));
    }

    match mc.commands().lock().await.send_device_query().await {
        Ok(info) => {
            log(&format!(
                "Device: {} {}",
                info.model.clone().unwrap_or_default(),
                info.version.clone().unwrap_or_default()
            ));
            *state.max_channels.lock().await = info.max_channels.unwrap_or(DEFAULT_MAX_CHANNELS);
        }
        // Not fatal: the radio already answered APPSTART. Channel-name lookup
        // falls back to the default channel count.
        Err(e) => log(&format!("Device query failed: {e}")),
    }

    refresh_contacts(state, mc)
        .await
        .map_err(|e| format!("MeshCore radio on {device} did not return its contacts: {e}"))
}

/// Record and log a failed connect; returns the message for the caller.
async fn connect_failed(state: &Arc<AppState>, msg: String) -> String {
    *state.last_error.lock().await = msg.clone();
    log(&format!("Failed to connect: {msg}"));
    println!();
    println!("  Troubleshooting:");
    println!("  1. Is the radio connected via USB?");
    println!("  2. Is it flashed with USB Companion firmware? (not BLE)");
    println!(
        "  3. Try another port (GET /api/ports, POST /api/connect) or pass --device explicitly (e.g. COM3 on Windows, /dev/cu.usbmodemXXXX on Mac, /dev/ttyACM0 on Linux)"
    );
    println!("  4. On Linux: sudo usermod -a -G dialout $USER");
    msg
}

/// Tear down the current connection, if any: unsubscribe, stop auto-fetch,
/// and abort the serial read/write tasks so the port is released.
async fn disconnect_radio(state: &Arc<AppState>) {
    let old = state.mc.lock().await.take();
    let subs: Vec<_> = state.subscriptions.lock().await.drain(..).collect();
    for sub in subs {
        sub.unsubscribe().await;
    }
    if let Some(mc) = old {
        log("Disconnecting from radio");
        mc.stop_auto_message_fetching().await;
        let _ = mc.disconnect().await;
        // Aborted tasks drop their port handles asynchronously; give them a
        // moment so reopening the same device doesn't hit "port busy".
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn handle_contact_message(state: Arc<AppState>, mc: Weak<MeshCore>, cm: ContactMessage) {
    let contact = match mc.upgrade() {
        Some(mc) => mc.get_contact_by_prefix(&cm.sender_prefix).await,
        None => None,
    };
    let sender = match contact {
        Some(c) if !c.adv_name.is_empty() => c.adv_name,
        _ => hex::encode(cm.sender_prefix).chars().take(8).collect(),
    };
    log(&format!("Received from {sender}: {}", truncate(&cm.text, 80)));
    push_received(&state, sender, cm.text).await;
}

async fn handle_channel_message(state: Arc<AppState>, cm: ChannelMessage) {
    let sender = format!("Channel {}", cm.channel_idx);
    log(&format!("Received from {sender}: {}", truncate(&cm.text, 80)));
    push_received(&state, sender, cm.text).await;
}

async fn push_received(state: &Arc<AppState>, from: String, text: String) {
    let mut q = state.received_queue.lock().await;
    q.push(ReceivedMessage {
        from,
        text,
        timestamp: chrono::Local::now().to_rfc3339(),
    });
    if q.len() > MAX_QUEUED_MESSAGES {
        q.remove(0);
    }
}

/// Truncate on a char boundary (never on a byte boundary) so multi-byte UTF-8
/// text received over RF can't panic the bridge.
fn truncate(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((idx, _)) => format!("{}...", &s[..idx]),
        None => s.to_string(),
    }
}

/// Fetch contacts into `contacts_db` and `meshcore_nodes.json`. On error the
/// existing list is left untouched.
pub async fn refresh_contacts(state: &Arc<AppState>, mc: &MeshCore) -> Result<(), String> {
    if let Err(e) = mc.ensure_contacts().await {
        log(&format!("Error refreshing contacts: {e}"));
        return Err(e.to_string());
    }
    let contacts = mc.contacts().await;
    let mut db = HashMap::new();
    for (key, c) in contacts.into_iter() {
        let pubkey_hex = hex::encode(c.public_key);
        let short: String = pubkey_hex.chars().take(8).collect();
        db.insert(
            key,
            ContactInfo {
                name: if c.adv_name.is_empty() { short } else { c.adv_name },
                pubkey: pubkey_hex,
                contact_type: c.contact_type.to_string(),
            },
        );
    }
    log(&format!("Contacts: {} loaded", db.len()));
    *state.contacts_db.lock().await = db.clone();
    if let Ok(json) = serde_json::to_string_pretty(&db) {
        let _ = tokio::fs::write(&state.node_db_file, json).await;
    }
    Ok(())
}

/// Equivalent of the Python bridge's send_message()/send_to_channel(): resolve
/// `destination` to a channel ("public", "#name", "#<index>") or a contact
/// (by name, hex pubkey prefix, or numeric index into the sorted contact
/// list), then send. Returns a human-readable confirmation string on success.
pub async fn resolve_and_send(
    state: &Arc<AppState>,
    mc: &MeshCore,
    destination: &str,
    message: &str,
) -> Result<String, String> {
    let lower = destination.to_lowercase();

    if lower == "public" {
        send_channel(mc, 0, message).await?;
        return Ok("Sent to Public channel".to_string());
    }
    if let Some(rest) = destination.strip_prefix('#') {
        if let Ok(idx) = rest.parse::<u8>() {
            send_channel(mc, idx, message).await?;
            return Ok(format!("Sent to channel {rest}"));
        }
        let max = *state.max_channels.lock().await;
        if let Some(idx) = find_channel_by_name(mc, rest, max).await {
            send_channel(mc, idx, message).await?;
            return Ok(format!("Sent to channel {rest}"));
        }
        return Err(format!("Channel '{destination}' not found"));
    }

    if let Some(contact) = mc.get_contact_by_name(destination).await {
        return send_to_contact(mc, contact, message).await;
    }
    if let Ok(bytes) = hex::decode(destination) {
        if let Some(contact) = mc.get_contact_by_prefix(&bytes).await {
            return send_to_contact(mc, contact, message).await;
        }
    }
    if let Ok(idx) = destination.parse::<usize>() {
        let contacts = mc.contacts().await;
        let mut sorted: Vec<Contact> = contacts.into_values().collect();
        sorted.sort_by(|a, b| a.adv_name.cmp(&b.adv_name));
        if let Some(contact) = sorted.into_iter().nth(idx) {
            return send_to_contact(mc, contact, message).await;
        }
    }

    Err(format!(
        "Contact '{destination}' not found. Use a contact name, pubkey prefix, or channel name (Public, #test)."
    ))
}

async fn send_channel(mc: &MeshCore, idx: u8, message: &str) -> Result<(), String> {
    mc.commands()
        .lock()
        .await
        .send_channel_msg(idx, message, None)
        .await
        .map_err(|e| format!("Send error: {e}"))
}

async fn send_to_contact(mc: &MeshCore, contact: Contact, message: &str) -> Result<String, String> {
    let name = contact.adv_name.clone();
    mc.commands()
        .lock()
        .await
        .send_msg(Destination::Contact(contact), message, None)
        .await
        .map(|_| format!("Sent to {name}"))
        .map_err(|e| format!("Send error: {e}"))
}

/// meshcore-rs only exposes get_channel(idx) one at a time (no "list all
/// channels" call), so a channel-by-name lookup means scanning indices.
async fn find_channel_by_name(mc: &MeshCore, name: &str, max_channels: u8) -> Option<u8> {
    for idx in 0..max_channels {
        if let Ok(info) = mc.commands().lock().await.get_channel(idx).await {
            if info.name.eq_ignore_ascii_case(name) {
                return Some(idx);
            }
        }
    }
    None
}
