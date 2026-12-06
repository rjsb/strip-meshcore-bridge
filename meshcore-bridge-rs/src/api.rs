use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::ports::list_ports;
use crate::radio::{connect_radio, refresh_contacts, resolve_and_send};
use crate::state::{AppState, ContactInfo};

#[derive(Deserialize)]
pub struct SendRequest {
    #[serde(default)]
    message: String,
    #[serde(default)]
    destination: String,
}

#[derive(Deserialize)]
pub struct ConnectRequest {
    #[serde(default)]
    device: String,
}

fn error(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"ok": false, "error": msg.into()})))
}

async fn status_json(state: &AppState) -> Value {
    let connected = state.mc.lock().await.is_some();
    let last_error = state.last_error.lock().await.clone();
    let contact_count = state.contacts_db.lock().await.len();
    let queued = state.received_queue.lock().await.len();
    let device = state.device.lock().await.clone();
    json!({
        "connected": connected,
        "error": if connected { String::new() } else { last_error },
        "contactCount": contact_count,
        "queuedMessages": queued,
        "device": device,
    })
}

pub async fn api_status(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(status_json(&state).await)
}

pub async fn api_ports() -> (StatusCode, Json<Value>) {
    match tokio::task::spawn_blocking(list_ports).await {
        Ok(Ok(ports)) => (StatusCode::OK, Json(json!({"ok": true, "ports": ports}))),
        Ok(Err(e)) => error(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, format!("Port listing failed: {e}")),
    }
}

pub async fn api_connect(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ConnectRequest>,
) -> (StatusCode, Json<Value>) {
    let device = body.device.trim();
    if device.is_empty() {
        return error(StatusCode::BAD_REQUEST, "Device is required");
    }
    match connect_radio(&state, device).await {
        Ok(()) => (StatusCode::OK, Json(status_json(&state).await)),
        Err(e) => error(StatusCode::SERVICE_UNAVAILABLE, e),
    }
}

pub async fn api_nodes(State(state): State<Arc<AppState>>) -> Json<HashMap<String, ContactInfo>> {
    Json(state.contacts_db.lock().await.clone())
}

pub async fn api_send(
    State(state): State<Arc<AppState>>,
    Json(body): Json<SendRequest>,
) -> (StatusCode, Json<Value>) {
    let mc = state.mc.lock().await.clone();
    let Some(mc) = mc else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ok": false, "error": "Radio not connected"})),
        );
    };
    let message = body.message.trim().to_string();
    let destination = body.destination.trim().to_string();
    if message.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "Message is empty"})),
        );
    }
    if destination.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"ok": false, "error": "Destination is required"})),
        );
    }
    match resolve_and_send(&state, &mc, &destination, &message).await {
        Ok(msg) => (
            StatusCode::OK,
            Json(json!({"ok": true, "message": msg, "length": message.len()})),
        ),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"ok": false, "error": e}))),
    }
}

pub async fn api_receive(State(state): State<Arc<AppState>>) -> Json<Value> {
    let mut q = state.received_queue.lock().await;
    let messages: Vec<_> = q.drain(..).collect();
    drop(q);
    Json(json!({ "messages": messages }))
}

pub async fn api_refresh(State(state): State<Arc<AppState>>) -> (StatusCode, Json<Value>) {
    let mc = state.mc.lock().await.clone();
    let Some(mc) = mc else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ok": false, "error": "Radio not connected"})),
        );
    };
    // Errors are logged; the response reports the (unchanged) count as before.
    let _ = refresh_contacts(&state, &mc).await;
    let count = state.contacts_db.lock().await.len();
    (StatusCode::OK, Json(json!({"ok": true, "contactCount": count})))
}
