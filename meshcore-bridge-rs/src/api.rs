use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::radio::{refresh_contacts, resolve_and_send};
use crate::state::{AppState, ContactInfo};

#[derive(Deserialize)]
pub struct SendRequest {
    #[serde(default)]
    message: String,
    #[serde(default)]
    destination: String,
}

pub async fn api_status(State(state): State<Arc<AppState>>) -> Json<Value> {
    let connected = state.mc.lock().await.is_some();
    let last_error = state.last_error.lock().await.clone();
    let contact_count = state.contacts_db.lock().await.len();
    let queued = state.received_queue.lock().await.len();
    Json(json!({
        "connected": connected,
        "error": if connected { String::new() } else { last_error },
        "contactCount": contact_count,
        "queuedMessages": queued,
    }))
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
    refresh_contacts(&state, &mc).await;
    let count = state.contacts_db.lock().await.len();
    (StatusCode::OK, Json(json!({"ok": true, "contactCount": count})))
}
