//! Select a registered window and accept replies only from its exact socket.
use super::*;

pub(super) fn window_name(desktop: bool) -> &'static str {
    if desktop {
        "desktop"
    } else {
        "browser"
    }
}

impl Inner {
    pub(super) fn selected_client(&self, desktop_only: bool) -> Option<u64> {
        self.order
            .iter()
            .rev()
            .copied()
            .find(|id| self.desktop_clients.contains(id))
            .or_else(|| {
                (!desktop_only)
                    .then(|| self.order.last().copied())
                    .flatten()
            })
    }
}

impl UiBridge {
    /// A reply must match the pending request's client, frame type and verb.
    pub fn resolve(&self, client_id: u64, mut value: Value) -> bool {
        let Some(request_id) = value.get("request_id").and_then(Value::as_u64) else {
            return false;
        };
        let response_type = value.get("type").and_then(Value::as_str);
        let response_verb = value.get("verb").and_then(Value::as_str);
        let mut g = self.inner.lock().expect("ui bridge lock");
        let matches = g.pending.get(&request_id).is_some_and(|pending| {
            pending.client_id == client_id
                && response_type == Some(pending.response_type)
                && pending.verb.as_deref() == response_verb
        });
        if !matches {
            return false;
        }
        let desktop = g.desktop_clients.contains(&client_id);
        value["window"] = serde_json::json!(window_name(desktop));
        if !desktop {
            if let Some(object) = value.as_object_mut() {
                object.remove("update");
            }
            if let Some(state) = value.get_mut("state").and_then(Value::as_object_mut) {
                state.remove("update");
            }
        }
        let pending = g
            .pending
            .remove(&request_id)
            .expect("matched pending request");
        let _ = pending.sender.send(Ok(value));
        true
    }
}

impl UiBridge {
    /// Request a reply from the selected UI client.
    pub async fn request(&self, msg: Value) -> Result<Value, CutError> {
        self.request_with_timeout(msg, std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .await
            .map_err(|refusal| refusal.error)
    }

    /// Select the window, inspect its own last report, and send the request
    /// under one lock so a newer window cannot race the visibility check.
    pub(crate) async fn request_visible(&self, message: Value) -> Result<Value, UiRequestError> {
        self.request_visible_with_timeout(
            message,
            std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS),
        )
        .await
    }

    pub(super) async fn request_visible_with_timeout(
        &self,
        message: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, UiRequestError> {
        let screenshot = message.get("type").and_then(Value::as_str) == Some("screenshot_request");
        let deadline = tokio::time::Instant::now() + timeout;
        let selected = if screenshot {
            self.inner
                .lock()
                .expect("ui bridge lock")
                .selected_client(false)
        } else {
            None
        };
        let first = self
            .request_visible_once(message.clone(), timeout, selected)
            .await?;
        if !screenshot
            || first
                .get("preview_frame_unverified")
                .and_then(Value::as_bool)
                != Some(true)
        {
            return Ok(first);
        }
        let first = truthful_preview(first);
        let remaining = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .saturating_sub(std::time::Duration::from_millis(50));
        if remaining.is_zero() {
            return Ok(first);
        }
        match self
            .request_visible_once(message, remaining, selected)
            .await
        {
            Ok(reply)
                if reply
                    .get("preview_frame_unverified")
                    .and_then(Value::as_bool)
                    == Some(true) =>
            {
                Ok(truthful_preview(reply))
            }
            Ok(reply) => Ok(reply),
            Err(_) => Ok(first),
        }
    }

    async fn request_visible_once(
        &self,
        mut message: Value,
        timeout: std::time::Duration,
        expected_client: Option<u64>,
    ) -> Result<Value, UiRequestError> {
        let kind = message.get("type").and_then(Value::as_str);
        let verb = message.get("verb").and_then(Value::as_str);
        let guarded = kind == Some("screenshot_request")
            || verb == Some("ui.highlight")
            || matches!(verb, Some("ui.preview" | "ui.view"));
        if !guarded {
            return self.request_with_timeout(message, timeout).await;
        }
        let (sender, receiver) = oneshot::channel();
        let (request_id, client_id, desktop, response_type, response_verb) = {
            let mut inner = self.inner.lock().expect("ui bridge lock");
            let client_id = inner.selected_client(false).ok_or_else(no_ui_client)?;
            if expected_client.is_some_and(|expected| expected != client_id) {
                return Err(no_ui_client().into());
            }
            let desktop = inner.desktop_clients.contains(&client_id);
            let state = if desktop {
                &inner.desktop_state
            } else {
                &inner.browser_state
            };
            if let Some(error) = visibility_refusal(
                state
                    .as_ref()
                    .filter(|(owner, _)| *owner == client_id)
                    .map(|(_, value)| value),
                desktop,
                verb,
            ) {
                return Err(UiRequestError::selected(error, desktop));
            }
            let outbound = inner
                .clients
                .get(&client_id)
                .ok_or_else(|| UiRequestError::selected(no_ui_client(), desktop))?
                .clone();
            let response_type = if kind == Some("screenshot_request") {
                "screenshot_result"
            } else {
                "ui_command_result"
            };
            let response_verb = verb.map(str::to_owned);
            inner.next_request += 1;
            let request_id = inner.next_request;
            message["request_id"] = serde_json::json!(request_id);
            inner.pending.insert(
                request_id,
                PendingRequest {
                    client_id,
                    response_type,
                    verb: response_verb.clone(),
                    sender,
                    visibility_guarded: true,
                },
            );
            if outbound.send(message.to_string()).is_err() {
                inner.unregister(client_id);
                return Err(UiRequestError::selected(no_ui_client(), desktop));
            }
            (request_id, client_id, desktop, response_type, response_verb)
        };
        let reply = match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err(CutError::new(
                error_codes::NO_UI_CLIENT,
                "UI client disconnected mid-request",
                "the interface disconnected before answering",
            )
            .with_suggested_action(
                "Reconnect the Cut window and check the current state before retrying the request.",
            )),
            Err(_) => {
                let mut inner = self.inner.lock().expect("ui bridge lock");
                inner.pending.remove(&request_id);
                let state = if desktop {
                    &inner.desktop_state
                } else {
                    &inner.browser_state
                };
                if let Some(error) = visibility_refusal(
                    state
                        .as_ref()
                        .filter(|(owner, _)| *owner == client_id)
                        .map(|(_, value)| value),
                    desktop,
                    response_verb.as_deref(),
                ) {
                    return Err(UiRequestError::selected(error, desktop));
                }
                Err(CutError::new(
                    error_codes::JOB_FAILED,
                    "UI client did not answer in time",
                    format!(
                        "no {response_type}{} for request {request_id} within {}ms",
                        response_verb
                            .as_deref()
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

/// Use the same refusal before sending, on a state report, and at the deadline.
pub(super) fn visibility_refusal(
    state: Option<&Value>,
    desktop: bool,
    verb: Option<&str>,
) -> Option<CutError> {
    let state = state?;
    if state.get("window_visible").and_then(Value::as_bool) == Some(false)
        && !(matches!(verb, Some("ui.preview" | "ui.view")) && !desktop)
    {
        let how = if !desktop {
            ""
        } else if cfg!(target_os = "macos") {
            " with ui.focus_window (or in a terminal on this Mac: open -b lv.shellx.cut)"
        } else {
            " with ui.focus_window"
        };
        let suffix = if verb.is_none() {
            "; render.frame gives the composed frame without the window"
        } else {
            ""
        };
        let action = format!(
            "restore the ShellX Cut window{how}, then call {} again{suffix}",
            verb.unwrap_or("ui.screenshot")
        );
        return Some(
            CutError::new(
                error_codes::JOB_FAILED,
                "The app window is not visible",
                "the app window is minimized or hidden, so there is no picture to take",
            )
            .with_suggested_action(action),
        );
    }
    if desktop && state.get("window_covered").and_then(Value::as_bool) == Some(true) {
        let how = if cfg!(target_os = "macos") {
            " with ui.focus_window (or in a terminal on this Mac: open -b lv.shellx.cut)"
        } else {
            " with ui.focus_window"
        };
        let action = format!(
            "bring the ShellX Cut window to the front{how}, then call {} again",
            verb.unwrap_or("ui.screenshot")
        );
        return Some(
            CutError::new(
                error_codes::JOB_FAILED,
                "The app window is covered",
                "the app window is covered by another window",
            )
            .with_suggested_action(action),
        );
    }
    None
}

pub(super) fn no_desktop_client() -> CutError {
    CutError::new(
        error_codes::NO_UI_CLIENT,
        "Update settings in the desktop app are not available yet.",
        "No desktop window is registered.",
    )
    .with_suggested_action(
        "Wait a moment and try again. The About page in the app works meanwhile.",
    )
}

pub(super) fn no_desktop_for_focus(headless: bool) -> CutError {
    if headless {
        CutError::new(
            error_codes::NO_UI_CLIENT,
            "No ShellX Cut desktop window is connected",
            "ui.focus_window requires a running ShellX Cut desktop app window; no interface is connected to the engine",
        )
        .with_suggested_action(
            "Open the ShellX Cut desktop app and wait for its window to connect, then retry ui.focus_window.",
        )
    } else {
        CutError::new(
            error_codes::NO_UI_CLIENT,
            "Only the ShellX Cut desktop app window can be brought to the front",
            "The connected interface is a browser tab, not the ShellX Cut desktop window",
        )
        .with_suggested_action(
            "Open the ShellX Cut desktop app to use ui.focus_window, or bring that browser window to the front manually.",
        )
    }
}

// Never relay a compositing claim from an answer that failed its own check.
fn truthful_preview(mut reply: Value) -> Value {
    if let Some(notes) = reply.get_mut("notes").and_then(Value::as_array_mut) {
        notes.retain(|note| {
            !note
                .as_str()
                .is_some_and(|text| text.contains("composited live <video>"))
        });
        notes.push(serde_json::json!("Treat the preview frame as not present in this picture: it is black or could not be verified. Use render.frame to inspect the composed frame."));
    } else {
        reply["notes"] = serde_json::json!(["Treat the preview frame as not present in this picture: it is black or could not be verified. Use render.frame to inspect the composed frame."]);
    }
    reply
}
