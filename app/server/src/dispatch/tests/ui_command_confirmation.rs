use super::*;
use tokio::sync::mpsc;

#[tokio::test]
async fn confirmed_ui_command_returns_only_the_correlated_applied_result() {
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.open",
            json!({"panel":"timeline"}),
            test_actor(),
        )
        .await
    });

    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    assert_eq!(outbound["type"], "ui_command");
    assert_eq!(outbound["verb"], "ui.open");
    let request_id = outbound["request_id"].as_u64().unwrap();
    assert!(state.ui_bridge.resolve(
        client_id,
        json!({
            "type":"ui_command_result",
            "request_id":request_id,
            "verb":"ui.open",
            "applied":true,
            "requested":{"panel":"timeline"},
            "surface":"timeline",
            "selector":"[data-cut-panel=\"timeline\"]",
            "state":{"schema":"shellx-cut/ui-state/2","state_revision":7}
        }),
    ));

    let result = worker.await.unwrap();
    assert!(result.ok, "{result:?}");
    let payload = result.result.unwrap();
    assert_eq!(payload["applied"], true);
    assert_eq!(payload["verb"], "ui.open");
    assert_eq!(payload["request_id"], request_id);
    assert_eq!(payload["requested"], json!({"panel":"timeline"}));
    assert_eq!(payload["state"]["state_revision"], 7);
}

#[tokio::test]
async fn rejected_or_noop_ui_command_is_not_a_success_envelope() {
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.playhead",
            json!({"at_ms":100}),
            test_actor(),
        )
        .await
    });

    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    let request_id = outbound["request_id"].as_u64().unwrap();
    assert!(state.ui_bridge.resolve(
        client_id,
        json!({
            "type":"ui_command_result",
            "request_id":request_id,
            "verb":"ui.playhead",
            "applied":false,
            "requested":{"at_ms":100},
            "state":{"schema":"shellx-cut/ui-state/2","state_revision":9},
            "error":{"code":"conflict","message":"playhead is already at 100 ms"}
        }),
    ));

    let result = worker.await.unwrap();
    assert!(!result.ok, "{result:?}");
    assert_eq!(result.error.as_ref().unwrap().code, error_codes::CONFLICT);
    assert!(result
        .error
        .as_ref()
        .unwrap()
        .cause
        .contains("applied:false"));
    assert_eq!(
        result.error.as_ref().unwrap().suggested_action.as_deref(),
        Some("inspect ui.state and available_surface_ids, then retry a valid visible target")
    );
    let payload = result.result.unwrap();
    assert_eq!(payload["applied"], false);
    assert_eq!(payload["request_id"], request_id);
    assert_eq!(payload["error"]["code"], "conflict");
}

#[tokio::test]
async fn rejected_ui_command_forwards_error_suggested_action() {
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.open",
            json!({"panel":"preview"}),
            test_actor(),
        )
        .await
    });

    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    let request_id = outbound["request_id"].as_u64().unwrap();
    let hint =
        "Close the open Music bed drawer with Escape or its Close button, then retry ui.open.";
    assert!(state.ui_bridge.resolve(
        client_id,
        json!({
            "type":"ui_command_result",
            "request_id":request_id,
            "verb":"ui.open",
            "applied":false,
            "requested":{"panel":"preview"},
            "state":{"schema":"shellx-cut/ui-state/2","state_revision":11},
            "error":{
                "code":"conflict",
                "message":"cannot open 'preview' while blocking drawer 'music' (Music bed) is open",
                "cause":"the Music bed drawer is open",
                "suggested_action":hint
            }
        }),
    ));

    let result = worker.await.unwrap();
    assert!(!result.ok, "{result:?}");
    let err = result.error.as_ref().expect("CutError on applied:false");
    assert_eq!(err.code, error_codes::CONFLICT);
    assert_eq!(err.cause, "the Music bed drawer is open");
    assert_eq!(err.suggested_action.as_deref(), Some(hint));
    let payload = result.result.as_ref().unwrap();
    assert_eq!(payload["error"]["cause"], "the Music bed drawer is open");
    assert_eq!(payload["error"]["suggested_action"], hint);
}

#[tokio::test]
async fn rejected_ui_command_uses_the_pages_plain_cause() {
    // A ui.* command refused because the person's control for the same move is
    // greyed carries that control's sentence as its cause (GREYING.md section 11).
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.open",
            json!({"panel":"timeline"}),
            test_actor(),
        )
        .await
    });

    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    let request_id = outbound["request_id"].as_u64().unwrap();
    let reason = "Stop the recording before leaving Record.";
    assert!(state.ui_bridge.resolve(
        client_id,
        json!({
            "type":"ui_command_result",
            "request_id":request_id,
            "verb":"ui.open",
            "applied":false,
            "requested":{"panel":"timeline"},
            "selector":"[data-cut-action=\"record-back-edit\"]",
            "state":{"schema":"shellx-cut/ui-state/2","state_revision":12,"controls":[]},
            "error":{
                "code":"conflict",
                "message":reason,
                "cause":reason,
                "suggested_action":"call screen_record.stop, then retry"
            }
        }),
    ));

    let result = worker.await.unwrap();
    assert!(!result.ok, "{result:?}");
    let err = result.error.as_ref().expect("CutError on applied:false");
    assert_eq!(err.cause, reason);
    assert_eq!(err.message, reason);
    assert_eq!(
        err.suggested_action.as_deref(),
        Some("call screen_record.stop, then retry")
    );
    let payload = result.result.unwrap();
    assert_eq!(
        payload["selector"],
        "[data-cut-action=\"record-back-edit\"]"
    );
}

#[tokio::test]
async fn rejected_ui_command_without_a_cause_keeps_the_relay_cause() {
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.playhead",
            json!({"at_ms":5}),
            test_actor(),
        )
        .await
    });
    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    let request_id = outbound["request_id"].as_u64().unwrap();
    assert!(state.ui_bridge.resolve(
        client_id,
        json!({
            "type":"ui_command_result",
            "request_id":request_id,
            "verb":"ui.playhead",
            "applied":false,
            "requested":{"at_ms":5},
            "state":{"schema":"shellx-cut/ui-state/2","state_revision":3},
            "error":{"code":"conflict","message":"playhead is already at 5 ms","cause":"   "}
        }),
    ));
    let result = worker.await.unwrap();
    let err = result.error.as_ref().expect("CutError on applied:false");
    assert_eq!(
        err.cause,
        format!("the connected UI returned applied:false for ui.playhead request {request_id}")
    );
}

#[tokio::test]
async fn ui_preview_is_relayed_with_its_composed_flag_and_confirmed() {
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.preview",
            json!({"composed":false}),
            test_actor(),
        )
        .await
    });

    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    assert_eq!(outbound["type"], "ui_command");
    assert_eq!(outbound["verb"], "ui.preview");
    assert_eq!(outbound["args"], json!({"composed":false}));
    let request_id = outbound["request_id"].as_u64().unwrap();
    assert!(state.ui_bridge.resolve(
        client_id,
        json!({
            "type":"ui_command_result",
            "request_id":request_id,
            "verb":"ui.preview",
            "applied":true,
            "requested":{"composed":false},
            "state":{"schema":"shellx-cut/ui-state/2","state_revision":12,"preview":{"mode":"live"}}
        }),
    ));

    let result = worker.await.unwrap();
    assert!(result.ok, "{result:?}");
    let payload = result.result.unwrap();
    assert_eq!(payload["applied"], true);
    assert_eq!(payload["verb"], "ui.preview");
    assert_eq!(payload["request_id"], request_id);
    assert_eq!(payload["requested"], json!({"composed":false}));
    assert_eq!(payload["state"]["preview"]["mode"], "live");
}

#[tokio::test]
async fn ui_preview_already_in_that_mode_is_refused_with_the_ui_reason() {
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.preview",
            json!({"composed":true}),
            test_actor(),
        )
        .await
    });

    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    let request_id = outbound["request_id"].as_u64().unwrap();
    assert!(state.ui_bridge.resolve(
        client_id,
        json!({
            "type":"ui_command_result",
            "request_id":request_id,
            "verb":"ui.preview",
            "applied":false,
            "requested":{"composed":true},
            "state":{"schema":"shellx-cut/ui-state/2","state_revision":13,"preview":{"mode":"composed"}},
            "error":{"code":"conflict","message":"the preview is already in composed mode"}
        }),
    ));

    let result = worker.await.unwrap();
    assert!(!result.ok, "{result:?}");
    let error = result.error.as_ref().expect("a no-op is an error envelope");
    assert_eq!(error.code, error_codes::CONFLICT);
    assert!(
        error.message.contains("already in composed mode"),
        "{error:?}"
    );
    assert!(error.suggested_action.is_some(), "{error:?}");
    let payload = result.result.unwrap();
    assert_eq!(payload["applied"], false);
    assert_eq!(payload["request_id"], request_id);
    assert_eq!(payload["state"]["preview"]["mode"], "composed");
}

#[tokio::test]
async fn ui_preview_refuses_a_bad_flag_before_reaching_the_ui_and_without_a_ui() {
    let state = AppState::new();
    // Not a boolean, and missing: refused by the input schema, nothing sent.
    for bad in [
        json!({"composed":"yes"}),
        json!({}),
        json!({"composed":true,"extra":1}),
    ] {
        let refused = dispatch(&state, "ui.preview", bad.clone(), test_actor()).await;
        assert!(!refused.ok, "{bad}");
        let error = refused.error.unwrap();
        assert_eq!(error.code, error_codes::INVALID_ARGS, "{bad}: {error:?}");
        assert!(error.message.contains("ui.preview"), "{error:?}");
    }
    // A valid request with no editor window open says so plainly.
    let headless = dispatch(&state, "ui.preview", json!({"composed":true}), test_actor()).await;
    assert!(!headless.ok);
    assert_eq!(
        headless.error.unwrap().code,
        error_codes::NO_UI_CLIENT,
        "valid args must reach the handler"
    );
}

#[tokio::test]
async fn ui_theme_refuses_bad_values_and_relays_valid_requests() {
    let state = AppState::new();
    for args in [
        json!({}),
        json!({"theme":"system"}),
        json!({"__bogus_arg__":1}),
    ] {
        let result = dispatch(&state, "ui.theme", args, test_actor()).await;
        let error = result.error.expect("invalid theme must be refused");
        assert_eq!(error.code, error_codes::INVALID_ARGS);
        assert!(!error.cause.is_empty());
        let action = error.suggested_action.unwrap();
        assert!(
            action.contains("dark") && action.contains("light"),
            "{action}"
        );
    }
    let no_ui = dispatch(&state, "ui.theme", json!({"theme":"dark"}), test_actor()).await;
    assert_eq!(no_ui.error.unwrap().code, error_codes::NO_UI_CLIENT);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.theme",
            json!({"theme":"light"}),
            test_actor(),
        )
        .await
    });
    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    assert_eq!(outbound["verb"], "ui.theme");
    assert_eq!(outbound["args"], json!({"theme":"light"}));
    let request_id = outbound["request_id"].as_u64().unwrap();
    assert!(state.ui_bridge.resolve(client_id, json!({"type":"ui_command_result", "request_id":request_id, "verb":"ui.theme", "applied":true, "changed":false, "state":{"theme":"light"}})));
    let result = worker.await.unwrap();
    assert!(result.ok);
    let result = result.result.unwrap();
    assert_eq!(result["changed"], false);
    assert_eq!(result["window"], "browser");
}

#[tokio::test]
async fn ui_keymap_validates_and_relays_profile_data() {
    let state = AppState::new();
    for args in [
        json!({}),
        json!({"operation":"bogus"}),
        json!({"operation":"read", "path":"/tmp/profile"}),
    ] {
        let result = dispatch(&state, "ui.keymap", args, test_actor()).await;
        let error = result.error.expect("bad arguments must be refused");
        assert_eq!(error.code, error_codes::INVALID_ARGS);
        assert!(!error.cause.is_empty());
        assert!(error.suggested_action.is_some());
    }
    let no_ui = dispatch(
        &state,
        "ui.keymap",
        json!({"operation":"read"}),
        test_actor(),
    )
    .await;
    assert_eq!(no_ui.error.unwrap().code, error_codes::NO_UI_CLIENT);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.keymap",
            json!({"operation":"export"}),
            test_actor(),
        )
        .await
    });
    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    assert_eq!(outbound["verb"], "ui.keymap");
    assert_eq!(outbound["args"], json!({"operation":"export"}));
    let request_id = outbound["request_id"].as_u64().unwrap();
    assert!(state.ui_bridge.resolve(client_id, json!({"type":"ui_command_result", "request_id":request_id, "verb":"ui.keymap", "applied":true, "changed":false, "keymap":{"profile":"{}"}, "state":{}})));
    let result = worker.await.unwrap();
    assert!(result.ok);
    let result = result.result.unwrap();
    assert_eq!(result["keymap"]["profile"], "{}");
    assert_eq!(result["window"], "browser");
}

#[tokio::test]
async fn ui_keymap_refusal_retains_every_profile_issue() {
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    let worker_state = state.clone();
    let worker = tokio::spawn(async move {
        dispatch(
            &worker_state,
            "ui.keymap",
            json!({"operation":"import", "profile":"{}"}),
            test_actor(),
        )
        .await
    });
    let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    let request_id = outbound["request_id"].as_u64().unwrap();
    assert!(state.ui_bridge.resolve(client_id, json!({
        "type":"ui_command_result", "request_id":request_id, "verb":"ui.keymap", "applied":false,
        "state":{}, "keymap":{"issues":["one: unknown action", "two: malformed shortcut"]},
        "error":{"code":"invalid_args", "message":"Profile has problems.", "cause":"Two entries are invalid.", "suggested_action":"Correct both entries."}
    })));
    let result = worker.await.unwrap();
    assert!(!result.ok);
    assert_eq!(result.result.as_ref().unwrap()["window"], "browser");
    let error = result.error.unwrap();
    assert_eq!(error.cause, "Two entries are invalid.");
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Correct both entries.")
    );
    assert_eq!(
        result.result.unwrap()["keymap"]["issues"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn ui_keymap_preserves_each_page_refusal() {
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state.ui_bridge.register(tx);
    for cause in [
        "Shortcut already used by Play / pause.",
        "Shortcut is reserved.",
        "Shortcut is malformed.",
        "Profile is too large.",
        "Unknown action.",
        "Shortcut storage is unavailable.",
    ] {
        let worker_state = state.clone();
        let worker = tokio::spawn(async move {
            dispatch(
                &worker_state,
                "ui.keymap",
                json!({"operation":"read"}),
                test_actor(),
            )
            .await
        });
        let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        let request_id = outbound["request_id"].as_u64().unwrap();
        assert!(state.ui_bridge.resolve(client_id, json!({
            "type":"ui_command_result", "request_id":request_id, "verb":"ui.keymap", "applied":false,
            "state":{}, "error":{"code":"invalid_args", "message":cause, "cause":cause, "suggested_action":"Correct the request and retry."}
        })));
        let error = worker.await.unwrap().error.unwrap();
        assert_eq!(error.cause, cause);
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Correct the request and retry.")
        );
    }
}
