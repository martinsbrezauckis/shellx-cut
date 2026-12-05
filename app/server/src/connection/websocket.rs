//! The private WebSocket handshake has no credential in its URL or subprotocol.
use super::{Principal, SessionRole};
use crate::state::AppState;
use axum::extract::ws::{Message, WebSocket};
use std::time::Duration;

pub(crate) async fn authenticate(socket: &mut WebSocket, state: &AppState) -> Option<Principal> {
    let message = tokio::time::timeout(Duration::from_secs(2), socket.recv())
        .await
        .ok()??
        .ok()?;
    let Message::Text(text) = message else {
        return None;
    };
    if text.len() > 256 {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    if value.get("type").and_then(|v| v.as_str()) != Some("session_auth") {
        return None;
    }
    let credential = value.get("session")?.as_str()?;
    let principal = state
        .connections
        .authenticate(credential, state.frame_generation())?;
    if principal.role != SessionRole::Editor {
        return None;
    }
    socket
        .send(Message::Text(r#"{"type":"session_ready"}"#.into()))
        .await
        .ok()?;
    Some(principal)
}
