use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use meshcore_rs::commands::Destination;
use meshcore_rs::events::{ChannelMessage, Contact, ContactMessage, EventPayload, EventType};
use meshcore_rs::MeshCore;

use crate::log;
use crate::state::{AppState, ContactInfo, ReceivedMessage};

const BAUD_RATE: u32 = 115_200;
const DEFAULT_MAX_CHANNELS: u8 = 8;
const MAX_QUEUED_MESSAGES: usize = 50;

pub async fn connect_radio(state: Arc<AppState>, device: String) {
    log(&format!("Connecting to MeshCore radio on {device}..."));

    // meshcore-rs's MeshCore::serial() opens the port internally and never
    // exposes it, so we can't assert DTR/RTS on the handle it actually uses.
    // As a best-effort nudge for USB CDC-ACM radios that need DTR high before
    // they'll stream data, briefly open the same path ourselves first.
    // Caveat: on some platforms (e.g. Linux ttys with HUPCL set) DTR can drop
    // again the moment this handle closes, before meshcore-rs opens its own -
    // if the radio still doesn't respond, this needs to move inside
    // meshcore-rs's own open_native_async() call instead (i.e. a fork).
    if let Err(e) = assert_dtr_rts(&device) {
        log(&format!("Warning: could not assert DTR/RTS on {device}: {e}"));
    } else {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    let mc = match MeshCore::serial(&device, BAUD_RATE).await {
        Ok(mc) => mc,
        Err(e) => {
            *state.last_error.lock().await = e.to_string();
            log(&format!("Failed to connect: {e}"));
            println!();
            println!("  Troubleshooting:");
            println!("  1. Is the radio connected via USB?");
            println!("  2. Is it flashed with USB Companion firmware? (not BLE)");
            println!(
                "  3. Try passing --device explicitly (e.g. COM3 on Windows, /dev/cu.usbmodemXXXX on Mac, /dev/ttyACM0 on Linux)"
            );
            println!("  4. On Linux: sudo usermod -a -G dialout $USER");
            return;
        }
    };
    log("Connected successfully");
    let mc = Arc::new(mc);

    if let Ok(info) = mc.commands().lock().await.send_device_query().await {
        log(&format!(
            "Device: {} {}",
            info.model.clone().unwrap_or_default(),
            info.version.clone().unwrap_or_default()
        ));
        *state.max_channels.lock().await = info.max_channels.unwrap_or(DEFAULT_MAX_CHANNELS);
    }

    refresh_contacts(&state, &mc).await;

    {
        let state = state.clone();
        let mc_for_lookup = mc.clone();
        mc.subscribe(EventType::ContactMsgRecv, HashMap::new(), move |event| {
            if let EventPayload::ContactMessage(cm) = event.payload {
                let state = state.clone();
                let mc_for_lookup = mc_for_lookup.clone();
                tokio::spawn(async move { handle_contact_message(state, mc_for_lookup, cm).await });
            }
        })
        .await;
    }
    {
        let state = state.clone();
        mc.subscribe(EventType::ChannelMsgRecv, HashMap::new(), move |event| {
            if let EventPayload::ChannelMessage(cm) = event.payload {
                let state = state.clone();
                tokio::spawn(async move { handle_channel_message(state, cm).await });
            }
        })
        .await;
    }

    mc.start_auto_message_fetching().await;
    log("Ready - listening for messages");

    *state.mc.lock().await = Some(mc);
}

fn assert_dtr_rts(device: &str) -> Result<(), serialport::Error> {
    let mut port = serialport::new(device, BAUD_RATE)
        .timeout(Duration::from_millis(500))
        .open()?;
    port.write_data_terminal_ready(true)?;
    port.write_request_to_send(true)?;
    Ok(())
}

async fn handle_contact_message(state: Arc<AppState>, mc: Arc<MeshCore>, cm: ContactMessage) {
    let sender = match mc.get_contact_by_prefix(&cm.sender_prefix).await {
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

pub async fn refresh_contacts(state: &Arc<AppState>, mc: &MeshCore) {
    if let Err(e) = mc.ensure_contacts().await {
        log(&format!("Error refreshing contacts: {e}"));
        return;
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
