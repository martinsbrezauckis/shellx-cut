//! Keep each registered window's state separate from the desktop updater observation.
use super::{UiBridge, Value};
use std::io::Write;
use std::time::{Duration, Instant};

const STATE_SCHEMA: &str = "shellx-cut/ui-state/2";
const MAX_STATE_BYTES: usize = 65_536;
const MAX_STATE_DEPTH: usize = 16;
const MAX_STATE_STRING_BYTES: usize = 4_096;
const REFUSAL_LOG_INTERVAL: Duration = Duration::from_secs(60);

// These names are written by selected_state, including the waiting explanation.
// `update` is admitted only from the verified desktop and is kept separately.
const ENGINE_STATE_FIELDS: [&str; 9] = [
    "schema",
    "state_window",
    "state_message",
    "cause",
    "suggested_action",
    "connected",
    "ui_clients",
    "desktop_connected",
    "update",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StatePushError {
    TooLarge,
    TooDeep,
    StringTooLong,
}

impl StatePushError {
    fn code(self) -> &'static str {
        match self {
            Self::TooLarge => "state_too_large",
            Self::TooDeep => "state_too_deep",
            Self::StringTooLong => "state_string_too_long",
        }
    }

    pub(crate) fn frame(self) -> String {
        let cause = match self {
            Self::TooLarge => "The window shared more state than Cut can keep.",
            Self::TooDeep => "The window's state has too many layers.",
            Self::StringTooLong => "The window's state contains text that is too long.",
        };
        serde_json::json!({
            "type": "ui_state_error",
            "error": {
                "code": self.code(),
                "message": "Cut could not share this window's state.",
                "cause": cause,
                "suggested_action": "Close extra panels or shorten displayed text, then try again."
            }
        })
        .to_string()
    }
}

struct LimitedWriter(usize);

impl Write for LimitedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_STATE_BYTES.saturating_sub(self.0) {
            return Err(std::io::Error::other("window state is too large"));
        }
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn check_state_value(value: &Value, depth: usize) -> Result<(), StatePushError> {
    if depth > MAX_STATE_DEPTH {
        return Err(StatePushError::TooDeep);
    }
    match value {
        Value::String(text) if text.len() > MAX_STATE_STRING_BYTES => {
            Err(StatePushError::StringTooLong)
        }
        Value::Array(items) => {
            for item in items {
                check_state_value(item, depth + 1)?;
            }
            Ok(())
        }
        Value::Object(fields) => {
            for (key, item) in fields {
                if key.len() > MAX_STATE_STRING_BYTES {
                    return Err(StatePushError::StringTooLong);
                }
                check_state_value(item, depth + 1)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn check_state(state: &Value) -> Result<(), StatePushError> {
    check_state_value(state, 1)?;
    serde_json::to_writer(LimitedWriter(0), state).map_err(|_| StatePushError::TooLarge)
}

impl UiBridge {
    fn log_state_refusal(&self, id: u64, error: StatePushError) {
        let mut inner = self.inner.lock().expect("ui bridge lock");
        let desktop = inner.desktop_clients.contains(&id);
        let slot = usize::from(!desktop);
        inner.state_refusals_by_kind[slot] = inner.state_refusals_by_kind[slot].saturating_add(1);
        let now = Instant::now();
        if inner.state_refusal_logged_at[slot]
            .is_none_or(|last| now.saturating_duration_since(last) >= REFUSAL_LOG_INTERVAL)
        {
            inner.state_refusal_logged_at[slot] = Some(now);
            tracing::warn!(
                client_kind = if desktop { "desktop" } else { "browser" },
                reason = error.code(),
                refusals = inner.state_refusals_by_kind[slot],
                "Window state push refused"
            );
        }
    }

    /// Store bounded ordinary fields from the sender. Only the verified desktop
    /// can supply an updater observation, and no page can store a reply field.
    pub(crate) fn record_state(&self, id: u64, mut state: Value) -> Result<Value, StatePushError> {
        if let Err(error) = check_state(&state) {
            self.log_state_refusal(id, error);
            return Err(error);
        }
        if !state.is_object() {
            state = serde_json::json!({});
        }
        let object = state.as_object_mut().expect("state object above");
        let update = object.remove("update");
        for name in ENGINE_STATE_FIELDS {
            object.remove(name);
        }

        let mut inner = self.inner.lock().expect("ui bridge lock");
        let desktop = inner.desktop_clients.contains(&id);
        if desktop {
            inner.desktop_state = Some((id, state.clone()));
            inner.desktop_update = update.map(|value| (id, value));
        } else if inner.clients.contains_key(&id) {
            inner.browser_state = Some((id, state.clone()));
        }
        if inner.clients.contains_key(&id) {
            let refusals: Vec<_> = inner
                .pending
                .iter()
                .filter_map(|(request_id, pending)| {
                    (pending.visibility_guarded && pending.client_id == id)
                        .then(|| {
                            super::routing::visibility_refusal(
                                Some(&state),
                                desktop,
                                pending.verb.as_deref(),
                            )
                        })
                        .flatten()
                        .map(|error| (*request_id, error))
                })
                .collect();
            for (request_id, error) in refusals {
                if let Some(pending) = inner.pending.remove(&request_id) {
                    let _ = pending.sender.send(Err(error));
                }
            }
        }
        state["state_window"] = serde_json::json!(if desktop { "desktop" } else { "browser" });
        Ok(state)
    }

    /// Return the selected window's own last push. A newly connected desktop
    /// must not inherit a browser's ordinary fields.
    pub fn selected_state(&self) -> Value {
        let inner = self.inner.lock().expect("ui bridge lock");
        let Some(id) = inner.selected_client(false) else {
            return serde_json::json!({});
        };
        let desktop = inner.desktop_clients.contains(&id);
        let stored = if desktop {
            &inner.desktop_state
        } else {
            &inner.browser_state
        };
        let mut state = stored
            .as_ref()
            .filter(|(owner, _)| *owner == id)
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| {
                let kind = if desktop { "desktop" } else { "browser" };
                serde_json::json!({
                    "state_message": format!("The {kind} window has not shared its state yet. Wait a moment and try again."),
                    "cause": format!("The {kind} window has not shared its state yet."),
                    "suggested_action": "Wait a moment and try again."
                })
            });
        state["schema"] = serde_json::json!(STATE_SCHEMA);
        state["state_window"] = serde_json::json!(if desktop { "desktop" } else { "browser" });
        if desktop {
            if let Some((owner, update)) = &inner.desktop_update {
                if *owner == id {
                    state["update"] = update.clone();
                }
            }
        }
        state["connected"] = serde_json::json!(true);
        state["ui_clients"] = serde_json::json!(inner.clients.len());
        state["desktop_connected"] = serde_json::json!(!inner.desktop_clients.is_empty());
        state
    }
}
