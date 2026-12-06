/// List candidate serial ports for a MeshCore radio.
///
/// Linux reads `/dev` directly for `ttyACM*` / `ttyUSB*`: the release build
/// targets musl, where serialport's libudev-based enumeration isn't available.
#[cfg(target_os = "linux")]
pub fn list_ports() -> Result<Vec<String>, String> {
    let mut ports: Vec<String> = std::fs::read_dir("/dev")
        .map_err(|e| format!("Failed to list /dev: {e}"))?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with("ttyACM") || name.starts_with("ttyUSB"))
        .map(|name| format!("/dev/{name}"))
        .collect();
    // Natural order, so ttyACM2 sorts before ttyACM10.
    ports.sort_by_key(|p| {
        let digits = p.len() - p.chars().rev().take_while(|c| c.is_ascii_digit()).count();
        (p[..digits].to_string(), p[digits..].parse::<u32>().unwrap_or(0))
    });
    Ok(ports)
}

#[cfg(not(target_os = "linux"))]
pub fn list_ports() -> Result<Vec<String>, String> {
    serialport::available_ports()
        .map(|ports| ports.into_iter().map(|p| p.port_name).collect())
        .map_err(|e| format!("Failed to list serial ports: {e}"))
}
