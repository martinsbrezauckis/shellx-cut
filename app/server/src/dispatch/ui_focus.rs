use super::*;

fn bounded_text(value: Option<&Value>, fallback: &str) -> String {
    value
        .and_then(Value::as_str)
        .map(|text| text.chars().take(500).collect::<String>())
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| fallback.to_owned())
}

fn valid_ui_refusal(reply: &Value) -> bool {
    reply
        .get("error")
        .and_then(Value::as_object)
        .is_some_and(|error| {
            ["code", "message", "cause", "suggested_action"]
                .iter()
                .all(|key| {
                    error
                        .get(*key)
                        .and_then(Value::as_str)
                        .is_some_and(|text| !text.trim().is_empty())
                })
        })
}

fn incomplete_focus_reply(window: Value, detail: &str) -> VerbResult {
    VerbResult {
        ok: false,
        result: Some(json!({"window": window})),
        op_ids: None,
        warnings: None,
        project_revision: None,
        error: Some(
            CutError::new(
                error_codes::JOB_FAILED,
                "The command returned an incomplete response",
                detail,
            )
            .with_suggested_action("Check the desktop window and retry ui.focus_window if needed."),
        ),
    }
}

/// `ui.focus_window {}` — ask the verified ShellX Cut desktop window to come
/// to the front (unminimize, show, focus) and return its honest readback.
pub(super) async fn ui_focus_window(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {}
    let _: Args = parse_args(args)?;

    let reply = state
        .ui_bridge
        .request(json!({"type": "ui_command", "verb": "ui.focus_window", "args": {}}))
        .await?;
    let window = reply["window"].clone();
    let Some(request_id) = reply.get("request_id").and_then(Value::as_u64) else {
        return Ok(incomplete_focus_reply(
            window,
            "the response did not include a valid request id",
        ));
    };
    let Some(applied) = reply.get("applied").and_then(Value::as_bool) else {
        return Ok(incomplete_focus_reply(
            window,
            "the response did not say whether the command was applied",
        ));
    };
    let in_front = match reply.get("in_front").and_then(Value::as_bool) {
        Some(value) => value,
        None if !applied && valid_ui_refusal(&reply) => false,
        None => {
            return Ok(incomplete_focus_reply(
                window,
                "the response did not report whether the window is in front",
            ));
        }
    };
    if in_front
        && (!applied
            || reply.get("focused").and_then(Value::as_bool) != Some(true)
            || reply.get("visible").and_then(Value::as_bool) != Some(true)
            || reply.get("minimized").and_then(Value::as_bool) != Some(false))
    {
        return Ok(incomplete_focus_reply(
            window,
            "the claimed foreground result did not have a consistent window readback",
        ));
    }
    let attention_requested = reply
        .get("attention_requested")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // Missing or unreadable state is unknown, not a measured false value.
    let focused = reply.get("focused").and_then(Value::as_bool);
    let visible = reply.get("visible").and_then(Value::as_bool);
    let minimized = reply.get("minimized").and_then(Value::as_bool);
    let fallback_reason = bounded_text(
        reply.get("error").and_then(|error| error.get("cause")),
        if in_front {
            "The ShellX Cut window is visible and focused in front."
        } else {
            "The ShellX Cut window did not become focused in front."
        },
    );
    let reason = bounded_text(reply.get("reason"), &fallback_reason);

    let mut result = json!({
        "applied": applied && in_front,
        "verb": "ui.focus_window",
        "request_id": request_id,
        "requested": {},
        "window": window,
        "in_front": in_front,
        "attention_requested": attention_requested,
        "focused": focused,
        "visible": visible,
        "minimized": minimized,
        "reason": reason,
        "state": reply.get("state").cloned().unwrap_or(Value::Null),
    });

    if applied && in_front {
        return Ok(VerbResult::ok(result));
    }

    let ui_error = reply.get("error").and_then(Value::as_object);
    let code = ui_error
        .and_then(|err| err.get("code"))
        .and_then(Value::as_str)
        .filter(|code| {
            matches!(
                *code,
                error_codes::INVALID_ARGS
                    | error_codes::NOT_FOUND
                    | error_codes::CONFLICT
                    | error_codes::NO_UI_CLIENT
            )
        })
        .unwrap_or(error_codes::CONFLICT);
    let message = bounded_text(
        ui_error.and_then(|err| err.get("message")),
        "The system did not bring the ShellX Cut window to the front",
    );
    let cause = bounded_text(ui_error.and_then(|err| err.get("cause")), &reason);
    let fallback_action = if attention_requested {
        "Ask the person to select the ShellX Cut window or its flashing taskbar or dock icon, then retry."
    } else {
        "Ask the person to click or switch to the ShellX Cut window, then retry."
    };
    let suggested_action = bounded_text(
        ui_error.and_then(|err| err.get("suggested_action")),
        fallback_action,
    );
    let error = CutError::new(code, message, cause).with_suggested_action(suggested_action);
    result["error"] = serde_json::to_value(&error)?;
    Ok(VerbResult {
        ok: false,
        result: Some(result),
        op_ids: None,
        warnings: None,
        project_revision: None,
        error: Some(error),
    })
}

#[cfg(test)]
#[path = "ui_focus_tests.rs"]
mod tests;
