mod api;
mod cors;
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

    let device = args.device.unwrap_or_else(|| {
        if cfg!(target_os = "linux") {
            "/dev/ttyACM0".to_string()
        } else {
            String::new()
        }
    });
    if device.is_empty() {
        eprintln!(
            "Please specify --device <port> (e.g. COM3 on Windows, /dev/cu.usbmodemXXXX on Mac, /dev/ttyACM0 on Linux)"
        );
        std::process::exit(1);
    }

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

    tokio::spawn(radio::connect_radio(state.clone(), device));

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
        .layer(cors)
        .with_state(state);

    log(&format!("Meshcore Bridge on http://localhost:{}", args.port));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port)).await?;
    axum::serve(listener, app).await?;

    Ok(())
}
