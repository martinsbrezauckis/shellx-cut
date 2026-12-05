//! ui_bridge.rs — server→UI-client command channel + screenshot relay
//! (public verb contract ui.* / "ui.screenshot is a verification PRIMITIVE").
//!
//! Role: tracks which WS connections belong to UI clients (they announce by
//! pushing `ui_state` or `ui_hello`), lets verbs send them commands
//! (`ui_command`), and correlates request/response pairs for both UI commands
//! (`ui_command` → `ui_command_result`) and screenshots
//! (`screenshot_request` → `screenshot_result`).
//!
//! Design: oneshot per pending request; UnboundedSender per UI socket.
//! The verified desktop answers UI requests while registered; otherwise the
//! newest browser answers. Update commands require the desktop.
//!
//! Dependencies: tokio sync, serde_json, cut-core (errors). Primary callers:
//! dispatch.rs (ui.* verbs), http.rs (WS handler registers/unregisters).

mod routing;
mod state;

use cut_core::{error_codes, CutError};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use subtle::ConstantTimeEq;
use tokio::sync::{mpsc, oneshot};

static DESKTOP_IDENTITY: OnceLock<Option<String>> = OnceLock::new();

/// Consume the private launch channel before starting threads or tools.
pub fn initialize_desktop_identity() {
    let _ = DESKTOP_IDENTITY.set(crate::desktop_identity_pipe::read_identity());
}

/// A separate role for the owned window, derived from the pipe-only launch root.
/// It is never published in discovery or shared with a proxy connector.
pub(crate) fn editor_session() -> Option<String> {
    use sha2::{Digest, Sha256};

    let identity = DESKTOP_IDENTITY.get()?.as_deref()?;
    if identity.len() != 64 {
        return None;
    }
    let mut root = [0u8; 32];
    for (index, byte) in root.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&identity[index * 2..index * 2 + 2], 16).ok()?;
    }
    let mut digest = Sha256::new();
    digest.update(b"shellx-cut/editor-session/v1\0");
    digest.update(root);
    Some(
        digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// How long a relayed UI request waits for the exact client response.
const REQUEST_TIMEOUT_SECS: u64 = 10;

/// Shared bridge handle (Arc inside, cheap clone).
#[derive(Clone)]
pub struct UiBridge {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Debug)]
pub(crate) struct UiRequestError {
    pub(crate) error: CutError,
    pub(crate) window: Option<&'static str>,
}

impl UiRequestError {
    fn selected(error: CutError, desktop: bool) -> Self {
        Self {
            error,
            window: Some(routing::window_name(desktop)),
        }
    }
}

impl From<CutError> for UiRequestError {
    fn from(error: CutError) -> Self {
        Self {
            error,
            window: None,
        }
    }
}

#[derive(Default)]
struct Inner {
    /// client_id → outbound text-frame sender. Insertion order tracked via
    /// `order` so "newest client" is well-defined.
    clients: HashMap<u64, mpsc::UnboundedSender<String>>,
    desktop_clients: std::collections::HashSet<u64>,
    desktop_update: Option<(u64, Value)>,
    desktop_state: Option<(u64, Value)>,
    browser_state: Option<(u64, Value)>,
    state_refusal_logged_at: [Option<std::time::Instant>; 2],
    state_refusals_by_kind: [u64; 2],
    desktop_identity: Option<String>,
    order: Vec<u64>,
    next_client: u64,
    /// request_id → waiting verb call, bound to the exact socket and response
    /// shape that received the request. A different tab must never be able to
    /// acknowledge another tab's command.
    pending: HashMap<u64, PendingRequest>,
    next_request: u64,
}

struct PendingRequest {
    client_id: u64,
    response_type: &'static str,
    verb: Option<String>,
    sender: oneshot::Sender<Result<Value, CutError>>,
    visibility_guarded: bool,
}

impl Inner {
    fn unregister(&mut self, id: u64) {
        self.clients.remove(&id);
        self.desktop_clients.remove(&id);
        if self
            .desktop_state
            .as_ref()
            .is_some_and(|(owner, _)| *owner == id)
        {
            self.desktop_state = None;
        }
        if self
            .browser_state
            .as_ref()
            .is_some_and(|(owner, _)| *owner == id)
        {
            self.browser_state = None;
        }
        if self
            .desktop_update
            .as_ref()
            .is_some_and(|(owner, _)| *owner == id)
        {
            self.desktop_update = None;
        }
        self.order.retain(|x| *x != id);
        // Dropping the senders wakes every waiter immediately with a
        // disconnect error; do not leave commands hanging for the timeout.
        self.pending.retain(|_, pending| pending.client_id != id);
    }
}

impl Default for UiBridge {
    fn default() -> Self {
        Self::with_desktop_identity(DESKTOP_IDENTITY.get().cloned().flatten())
    }
}

impl UiBridge {
    pub fn with_desktop_identity(identity: Option<String>) -> Self {
        let identity = identity
            .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()));
        Self {
            inner: Arc::new(Mutex::new(Inner {
                desktop_identity: identity,
                ..Inner::default()
            })),
        }
    }

    pub(crate) fn is_desktop(&self, id: u64) -> bool {
        self.inner
            .lock()
            .expect("ui bridge lock")
            .desktop_clients
            .contains(&id)
    }

    /// Register a WS connection as a UI client; returns its id (used to
    /// unregister on disconnect).
    pub fn register(&self, tx: mpsc::UnboundedSender<String>) -> u64 {
        self.register_with_identity(tx, None)
    }

    pub fn register_with_identity(
        &self,
        tx: mpsc::UnboundedSender<String>,
        identity: Option<&str>,
    ) -> u64 {
        let mut g = self.inner.lock().expect("ui bridge lock");
        let desktop =
            g.desktop_identity
                .as_deref()
                .zip(identity)
                .is_some_and(|(expected, supplied)| {
                    expected.len() == supplied.len()
                        && bool::from(expected.as_bytes().ct_eq(supplied.as_bytes()))
                });
        g.next_client += 1;
        let id = g.next_client;
        g.clients.insert(id, tx);
        if desktop {
            g.desktop_clients.insert(id);
        }
        g.order.push(id);
        id
    }

    pub(crate) fn upgrade_desktop(&self, id: u64, identity: Option<&str>) -> bool {
        let mut g = self.inner.lock().expect("ui bridge lock");
        let valid =
            g.desktop_identity
                .as_deref()
                .zip(identity)
                .is_some_and(|(expected, supplied)| {
                    expected.len() == supplied.len()
                        && bool::from(expected.as_bytes().ct_eq(supplied.as_bytes()))
                });
        if valid && g.clients.contains_key(&id) {
            g.desktop_clients.insert(id);
        }
        g.desktop_clients.contains(&id)
    }

    /// Remove a disconnected client.
    pub fn unregister(&self, id: u64) {
        let mut g = self.inner.lock().expect("ui bridge lock");
        g.unregister(id);
    }

    pub fn client_count(&self) -> usize {
        self.inner.lock().expect("ui bridge lock").clients.len()
    }

    async fn request_with_timeout(
        &self,
        mut msg: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, UiRequestError> {
        let (tx, rx) = oneshot::channel();
        let (request_id, response_type, verb, desktop) = {
            let mut g = self.inner.lock().expect("ui bridge lock");
            let command = (msg.get("type").and_then(Value::as_str) == Some("ui_command"))
                .then(|| msg.get("verb").and_then(Value::as_str))
                .flatten();
            let client_id = g
                .selected_client(matches!(command, Some("ui.update" | "ui.focus_window")))
                .ok_or_else(|| match command {
                    Some("ui.update") => routing::no_desktop_client(),
                    Some("ui.focus_window") => routing::no_desktop_for_focus(g.clients.is_empty()),
                    _ => no_ui_client(),
                })?;
            let desktop = g.desktop_clients.contains(&client_id);
            let sender = g
                .clients
                .get(&client_id)
                .ok_or_else(|| UiRequestError::selected(no_ui_client(), desktop))?
                .clone();
            let request_type = msg.get("type").and_then(Value::as_str).unwrap_or_default();
            let (response_type, verb) = match request_type {
                "screenshot_request" => ("screenshot_result", None),
                "ui_command" => (
                    "ui_command_result",
                    msg.get("verb").and_then(Value::as_str).map(str::to_owned),
                ),
                _ => {
                    return Err(CutError::new(
                        error_codes::INVALID_ARGS,
                        "unsupported UI bridge request",
                        format!("request type '{request_type}' cannot receive a response"),
                    )
                    .with_suggested_action("Use a supported interface request and try again.")
                    .into());
                }
            };
            g.next_request += 1;
            let rid = g.next_request;
            msg["request_id"] = serde_json::json!(rid);
            g.pending.insert(
                rid,
                PendingRequest {
                    client_id,
                    response_type,
                    verb: verb.clone(),
                    sender: tx,
                    visibility_guarded: false,
                },
            );
            // Select the newest client, register the pending request, and send
            // while holding one lock. That prevents a newer tab from stealing
            // the correlation between selection and delivery.
            if sender.send(msg.to_string()).is_err() {
                g.unregister(client_id);
                return Err(UiRequestError::selected(no_ui_client(), desktop));
            }
            (rid, response_type, verb, desktop)
        };
        let reply = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(v)) => v,
            Ok(Err(_)) => Err(CutError::new(
                error_codes::NO_UI_CLIENT,
                "UI client disconnected mid-request",
                "the interface disconnected before answering",
            )
            .with_suggested_action(
                "Reconnect the Cut window and check the current state before retrying the request.",
            )),
            Err(_) => {
                self.inner
                    .lock()
                    .expect("ui bridge lock")
                    .pending
                    .remove(&request_id);
                Err(CutError::new(
                    error_codes::JOB_FAILED,
                    "UI client did not answer in time",
                    format!(
                        "no {response_type}{} for request {request_id} within {}ms",
                        verb.as_deref()
                            .map(|name| format!(" for {name}"))
                            .unwrap_or_default(),
                        timeout.as_millis()
                    ),
                )
                .with_suggested_action(
                    "check that the Cut window is responsive and connected, then retry",
                ))
            }
        };
        reply.map_err(|error| UiRequestError::selected(error, desktop))
    }
}

/// Shared actionable "no UI connected" error.
fn no_ui_client() -> CutError {
    CutError::new(
        error_codes::NO_UI_CLIENT,
        "no UI client is connected",
        "ui relay needs a browser tab running the app, connected over /api/events",
    )
    .with_suggested_action(
        "call system.doctor to read the live loopback address, then open it in a browser (or use render.frame for composed pixels)",
    )
}

#[cfg(test)]
mod tests;
