mod api;
mod config;
mod cors;
mod ports;
mod radio;
mod state;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::http::{header, HeaderValue, Method};
use axum::routing::{get, post};
use axum::Router;
use clap::{Parser, ValueEnum};
use tower_http::cors::{AllowOrigin, CorsLayer};

use state::{AppState, ContactInfo};

const NODE_DB_FILE: &str = "meshcore_nodes.json";
const DEFAULT_HTTP_PORT: u16 = 5199;

#[derive(Clone, Copy, ValueEnum, Debug)]
enum LogLevel {
    Normal,
    Verbose,
}

#[derive(Parser, Debug)]
#[command(
    name = "meshcore-bridge",
    about = "HTTP bridge between Response Creator and a MeshCore radio"
)]
struct Args {
    #[arg(long, default_value_t = DEFAULT_HTTP_PORT)]
    port: u16,
    /// Serial port, e.g. COM3 (Windows), /dev/cu.usbmodemXXXX (Mac), /dev/ttyACM0 (Linux)
    #[arg(long)]
    device: Option<String>,
    #[arg(long, value_enum, default_value_t = LogLevel::Normal)]
    logging: LogLevel,
    /// Don't open the browser when the HTTP server starts
    #[arg(long)]
    no_browser: bool,
}

pub fn ts() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

pub fn log(msg: &str) {
    println!("[{}] {}", ts(), msg);
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let verbose = matches!(args.logging, LogLevel::Verbose);

    let node_db_file = PathBuf::from(NODE_DB_FILE);
    let contacts_db: HashMap<String, ContactInfo> = if node_db_file.exists() {
        std::fs::read_to_string(&node_db_file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    } else {
        HashMap::new()
    };
    if verbose && !contacts_db.is_empty() {
        log(&format!(
            "Loaded {} contacts from {NODE_DB_FILE}",
            contacts_db.len()
        ));
    }

    let state = Arc::new(AppState::new(node_db_file, contacts_db, verbose));

    // Device precedence: --device, then the last successful device saved in
    // meshcore-bridge.json, then the first detected port. The radio connects
    // in the background; the HTTP server comes up regardless of the outcome.
    let device = match args.device.filter(|d| !d.trim().is_empty()) {
        Some(d) => Some(d),
        None => config::load_device().or_else(|| {
            let found = ports::list_ports().ok()?.into_iter().next()?;
            log(&format!("Auto-detected serial port {found}"));
            Some(found)
        }),
    };
    match device {
        Some(device) => {
            let state = state.clone();
            tokio::spawn(async move {
                let _ = radio::connect_radio(&state, &device).await;
            });
        }
        None => {
            let msg = "No serial port found. Connect the radio, then choose a port via POST /api/connect.";
            *state.last_error.lock().await = msg.to_string();
            log(msg);
        }
    }

    let cors = CorsLayer::new()
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([header::CONTENT_TYPE])
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _| {
            origin
                .to_str()
                .map(cors::is_allowed_origin)
                .unwrap_or(false)
        }));

    let app = Router::new()
        .route("/api/status", get(api::api_status))
        .route("/api/nodes", get(api::api_nodes))
        .route("/api/send", post(api::api_send))
        .route("/api/receive", get(api::api_receive))
        .route("/api/refresh", post(api::api_refresh))
        .route("/api/ports", get(api::api_ports))
        .route("/api/connect", post(api::api_connect))
        .layer(cors)
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port)).await?;
    let url = format!("http://localhost:{}", args.port);
    log(&format!("Meshcore Bridge on {url}"));
    if !args.no_browser {
        open_browser(&url);
    }
    axum::serve(listener, app).await?;

    Ok(())
}

/// Best-effort: open `url` in the default browser. Failure is logged only.
fn open_browser(url: &str) {
    use std::process::{Command, Stdio};
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    let spawned = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        // Reap the launcher so it doesn't linger as a zombie.
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => log(&format!("Could not open browser ({e}); visit {url} manually")),
    }
}
