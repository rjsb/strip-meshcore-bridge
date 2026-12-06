use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use meshcore_rs::events::Subscription;
use meshcore_rs::MeshCore;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

#[derive(Clone, Serialize, Deserialize)]
pub struct ContactInfo {
    pub name: String,
    pub pubkey: String,
    #[serde(rename = "type")]
    pub contact_type: String,
}

#[derive(Clone, Serialize)]
pub struct ReceivedMessage {
    pub from: String,
    pub text: String,
    pub timestamp: String,
}

pub struct AppState {
    pub mc: Mutex<Option<Arc<MeshCore>>>,
    /// Current or last-tried serial port ("" if none tried yet).
    pub device: Mutex<String>,
    /// Serializes connect/reconnect so two /api/connect calls can't race.
    pub connect_lock: Mutex<()>,
    /// Message subscriptions on the current connection, dropped on reconnect.
    pub subscriptions: Mutex<Vec<Subscription>>,
    pub last_error: Mutex<String>,
    pub contacts_db: Mutex<HashMap<String, ContactInfo>>,
    pub received_queue: Mutex<Vec<ReceivedMessage>>,
    /// Cached from the device's DeviceInfoData at connect time; used to bound
    /// channel-name lookups since meshcore-rs has no "list all channels" call.
    pub max_channels: Mutex<u8>,
    pub node_db_file: PathBuf,
    pub verbose: bool,
}

impl AppState {
    pub fn new(
        node_db_file: PathBuf,
        contacts_db: HashMap<String, ContactInfo>,
        verbose: bool,
    ) -> Self {
        Self {
            mc: Mutex::new(None),
            device: Mutex::new(String::new()),
            connect_lock: Mutex::new(()),
            subscriptions: Mutex::new(Vec::new()),
            last_error: Mutex::new(String::new()),
            contacts_db: Mutex::new(contacts_db),
            received_queue: Mutex::new(Vec::new()),
            max_channels: Mutex::new(8),
            node_db_file,
            verbose,
        }
    }
}
