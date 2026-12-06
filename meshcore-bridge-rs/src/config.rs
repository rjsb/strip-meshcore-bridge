use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::log;

const CONFIG_FILE: &str = "meshcore-bridge.json";

/// `meshcore-bridge.json` next to the executable (not the working directory),
/// so the saved device follows the binary however it's launched.
fn config_path() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join(CONFIG_FILE))
}

fn read_config() -> Map<String, Value> {
    config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default()
}

/// The last device that connected successfully, if any.
pub fn load_device() -> Option<String> {
    match read_config().get("device") {
        Some(Value::String(d)) if !d.trim().is_empty() => Some(d.trim().to_string()),
        _ => None,
    }
}

/// Record `device` as the last successful connection. Other keys in the file
/// are preserved. Failures are logged, never fatal.
pub fn save_device(device: &str) {
    let Some(path) = config_path() else {
        log("Could not locate executable directory; device not saved");
        return;
    };
    let mut config = read_config();
    config.insert("device".to_string(), Value::String(device.to_string()));
    let result = serde_json::to_string_pretty(&Value::Object(config))
        .map_err(|e| e.to_string())
        .and_then(|json| std::fs::write(&path, json).map_err(|e| e.to_string()));
    if let Err(e) = result {
        log(&format!("Could not save device to {}: {e}", path.display()));
    }
}
