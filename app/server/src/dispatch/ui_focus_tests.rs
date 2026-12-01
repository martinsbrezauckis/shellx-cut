use super::super::*;
use cut_core::ActorKind;
use tokio::sync::mpsc;

fn test_actor() -> Actor {
    Actor {
        kind: ActorKind::Agent,
        name: "test".into(),
        via: "test".into(),
        request: None,
    }
}

#[tokio::test]
async fn ui_focus_window_returns_in_front_when_desktop_confirms_focus_and_visibility() {
    let mut state = AppState::new();
    state.ui_bridge = crate::ui_bridge::UiBridge::with_desktop_identity(Some("a".repeat(64)));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let desktop = state
        .ui_bridge
        .register_with_identity(tx, Some(&"a".repeat(64)));

    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(&worker_state, "ui.focus_window", json!({}), test_actor()).await
    });

    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    assert_eq!(outbound["type"], "ui_command");
    assert_eq!(outbound["verb"], "ui.focus_window");
    let request_id = outbound["request_id"].as_u64().unwrap();
    assert!(state.ui_bridge.resolve(
        desktop,
        json!({
            "type": "ui_command_result",
            "request_id": request_id,
            "verb": "ui.focus_window",
            "applied": true,
            "in_front": true,
            "attention_requested": false,
            "focused": true,
            "visible": true,
            "minimized": false,
            "reason": "The ShellX Cut window is visible and focused in front.",
            "state": {"schema": "shellx-cut/ui-state/2", "state_revision": 3}
        })
    ));

    let res = worker.await.unwrap();
    assert!(res.ok, "{res:?}");
    let payload = res.result.unwrap();
    assert_eq!(payload["window"], "desktop");
    assert_eq!(payload["in_front"], true);
    assert_eq!(payload["attention_requested"], false);
    assert_eq!(payload["focused"], true);
    assert_eq!(payload["visible"], true);
    assert_eq!(payload["minimized"], false);
    assert_eq!(
        payload["reason"],
        "The ShellX Cut window is visible and focused in front."
    );
}

#[tokio::test]
async fn ui_focus_window_reports_attention_requested_when_system_refuses_foreground() {
    let mut state = AppState::new();
    state.ui_bridge = crate::ui_bridge::UiBridge::with_desktop_identity(Some("b".repeat(64)));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let desktop = state
        .ui_bridge
        .register_with_identity(tx, Some(&"b".repeat(64)));

    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(&worker_state, "ui.focus_window", json!({}), test_actor()).await
    });

    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    let request_id = outbound["request_id"].as_u64().unwrap();
    let reason = "The system kept another window in focus and did not bring the ShellX Cut window to the front; attention was requested on the window.";
    assert!(state.ui_bridge.resolve(
        desktop,
        json!({
            "type": "ui_command_result",
            "request_id": request_id,
            "verb": "ui.focus_window",
            "applied": false,
            "in_front": false,
            "attention_requested": true,
            "focused": false,
            "visible": true,
            "minimized": false,
            "reason": reason,
            "state": {"schema": "shellx-cut/ui-state/2", "state_revision": 4},
            "error": {
                "code": "conflict",
                "message": "The system did not bring the ShellX Cut window to the front",
                "cause": reason,
                "suggested_action": "Ask the person to select the ShellX Cut window or its flashing taskbar or dock icon, then retry."
            }
        })
    ));

    let res = worker.await.unwrap();
    assert!(!res.ok, "{res:?}");
    let payload = res.result.unwrap();
    assert_eq!(payload["window"], "desktop");
    assert_eq!(payload["applied"], false);
    assert_eq!(payload["in_front"], false);
    assert_eq!(payload["attention_requested"], true);
    assert_eq!(payload["focused"], false);
    assert_eq!(payload["reason"], reason);
    let err = res.error.unwrap();
    assert_eq!(err.code, error_codes::CONFLICT);
    assert_eq!(err.cause, reason);
}

#[tokio::test]
async fn ui_focus_window_refuses_inconsistent_or_missing_readback() {
    for readback in [
        json!({}),
        json!({"focused": false, "visible": true, "minimized": false}),
        json!({"focused": true, "visible": false, "minimized": false}),
        json!({"focused": true, "visible": true, "minimized": true}),
    ] {
        let mut state = AppState::new();
        state.ui_bridge = crate::ui_bridge::UiBridge::with_desktop_identity(Some("d".repeat(64)));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let desktop = state
            .ui_bridge
            .register_with_identity(tx, Some(&"d".repeat(64)));
        let worker_state = state.clone();
        let worker = tokio::spawn(async move {
            dispatch(&worker_state, "ui.focus_window", json!({}), test_actor()).await
        });
        let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        let mut reply = json!({
            "type": "ui_command_result", "request_id": outbound["request_id"],
            "verb": "ui.focus_window", "applied": true, "in_front": true,
        });
        reply
            .as_object_mut()
            .unwrap()
            .extend(readback.as_object().unwrap().clone());
        assert!(state.ui_bridge.resolve(desktop, reply));
        let result = worker.await.unwrap();
        assert!(
            !result.ok,
            "unverified readback must not be reported in front: {result:?}"
        );
    }
}

#[tokio::test]
async fn ui_focus_window_preserves_unknown_window_readback() {
    let mut state = AppState::new();
    state.ui_bridge = crate::ui_bridge::UiBridge::with_desktop_identity(Some("f".repeat(64)));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let desktop = state
        .ui_bridge
        .register_with_identity(tx, Some(&"f".repeat(64)));
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(&worker_state, "ui.focus_window", json!({}), test_actor()).await
    });
    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    assert!(state.ui_bridge.resolve(
        desktop,
        json!({
            "type": "ui_command_result", "request_id": outbound["request_id"],
            "verb": "ui.focus_window", "applied": false, "in_front": false,
            "attention_requested": true, "focused": null, "visible": null, "minimized": null,
            "reason": "The window state could not be read back."
        })
    ));
    let result = worker.await.unwrap();
    assert!(!result.ok);
    let payload = result.result.unwrap();
    assert!(payload["focused"].is_null());
    assert!(payload["visible"].is_null());
    assert!(payload["minimized"].is_null());
    assert_eq!(payload["attention_requested"], true);
}

#[tokio::test]
async fn ui_focus_window_preserves_shell_refusal_without_readback() {
    let mut state = AppState::new();
    state.ui_bridge = crate::ui_bridge::UiBridge::with_desktop_identity(Some("e".repeat(64)));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let desktop = state
        .ui_bridge
        .register_with_identity(tx, Some(&"e".repeat(64)));
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(&worker_state, "ui.focus_window", json!({}), test_actor()).await
    });
    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    assert!(state.ui_bridge.resolve(
        desktop,
        json!({
            "type": "ui_command_result", "request_id": outbound["request_id"],
            "verb": "ui.focus_window", "applied": false,
            "error": {
                "code": "conflict",
                "message": "The app connection is unavailable.",
                "cause": "The app connection is unavailable.",
                "suggested_action": "Open or click the ShellX Cut desktop window directly, then try again."
            }
        })
    ));
    let result = worker.await.unwrap();
    assert!(!result.ok);
    let payload = result.result.unwrap();
    assert_eq!(payload["reason"], "The app connection is unavailable.");
    assert!(payload["focused"].is_null());
    assert!(payload["visible"].is_null());
    assert!(payload["minimized"].is_null());
    let error = result.error.unwrap();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(error.message, "The app connection is unavailable.");
    assert_eq!(error.cause, "The app connection is unavailable.");
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Open or click the ShellX Cut desktop window directly, then try again.")
    );
}

#[tokio::test]
async fn ui_focus_window_does_not_accept_malformed_refusals_or_successes() {
    for (applied, error) in [
        (
            true,
            json!({"code":"conflict", "message":"no", "cause":"no", "suggested_action":"retry"}),
        ),
        (
            false,
            json!({"code":"conflict", "message":"no", "cause":"no"}),
        ),
        (false, Value::Null),
    ] {
        let mut state = AppState::new();
        state.ui_bridge = crate::ui_bridge::UiBridge::with_desktop_identity(Some("1".repeat(64)));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let desktop = state
            .ui_bridge
            .register_with_identity(tx, Some(&"1".repeat(64)));
        let worker_state = state.clone();
        let worker = tokio::spawn(async move {
            dispatch(&worker_state, "ui.focus_window", json!({}), test_actor()).await
        });
        let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        assert!(state.ui_bridge.resolve(
            desktop,
            json!({"type":"ui_command_result", "request_id":outbound["request_id"],
                   "verb":"ui.focus_window", "applied":applied, "error":error})
        ));
        let result = worker.await.unwrap();
        assert!(!result.ok);
        assert_eq!(
            result.error.unwrap().message,
            "The command returned an incomplete response"
        );
    }
}

#[tokio::test]
async fn ui_focus_window_refuses_headless_and_browser_clients_and_rejects_extra_args() {
    let mut state = AppState::new();
    state.ui_bridge = crate::ui_bridge::UiBridge::with_desktop_identity(Some("c".repeat(64)));

    let extra = dispatch(
        &state,
        "ui.focus_window",
        json!({"extra": true}),
        test_actor(),
    )
    .await
    .error
    .expect("extra args must fail schema validation");
    assert_eq!(extra.code, error_codes::INVALID_ARGS);

    let headless = dispatch(&state, "ui.focus_window", json!({}), test_actor())
        .await
        .error
        .expect("headless must fail");
    assert_eq!(headless.code, error_codes::NO_UI_CLIENT);
    assert!(headless.message.contains("desktop window"));
    assert!(headless.suggested_action.is_some());

    let (browser_tx, mut browser_rx) = mpsc::unbounded_channel();
    state.ui_bridge.register(browser_tx);
    let browser_err = dispatch(&state, "ui.focus_window", json!({}), test_actor())
        .await
        .error
        .expect("browser-only must fail");
    assert_eq!(browser_err.code, error_codes::NO_UI_CLIENT);
    assert!(browser_err.message.contains("desktop app window"));
    assert!(browser_err.cause.contains("browser"));
    assert!(browser_err.suggested_action.is_some());
    assert!(browser_rx.try_recv().is_err());
}
