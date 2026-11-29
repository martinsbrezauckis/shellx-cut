use crate::ui_bridge::UiBridge;
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;

/// Register the socket or authenticate its first successful desktop upgrade.
pub(super) fn hello(
    bridge: &UiBridge,
    client: &mut Option<u64>,
    sender: &UnboundedSender<String>,
    frame: &Value,
) -> Option<String> {
    let identity = frame.get("desktop_identity").and_then(Value::as_str);
    let desktop = match *client {
        Some(id) => {
            if bridge.is_desktop(id) {
                return None;
            }
            bridge.upgrade_desktop(id, identity)
        }
        None => {
            let id = bridge.register_with_identity(sender.clone(), identity);
            *client = Some(id);
            bridge.is_desktop(id)
        }
    };
    Some(json!({"type": "ui_registered", "desktop": desktop}).to_string())
}
