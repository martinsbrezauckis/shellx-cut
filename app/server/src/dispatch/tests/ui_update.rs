use super::*;
use tokio::sync::mpsc;

#[tokio::test]
async fn ui_update_contract_refusals_and_relay() {
    let mut state = AppState::new();
    state.ui_bridge = crate::ui_bridge::UiBridge::with_desktop_identity(Some("a".repeat(64)));
    let spec = state.registry.get("ui.update").expect("update verb");
    assert_eq!(
        spec.args["properties"]["operation"]["enum"],
        json!(["read", "check"])
    );
    assert_eq!(spec.args["additionalProperties"], false);
    for args in [
        json!({}),
        json!({"operation":"read", "extra":true}),
        json!({"operation":"set_check_on_launch", "value":true}),
    ] {
        let error = dispatch(&state, "ui.update", args, test_actor())
            .await
            .error
            .expect("invalid update arguments must be refused");
        assert_eq!(error.code, error_codes::INVALID_ARGS);
        assert!(!error.cause.is_empty());
        assert!(error.suggested_action.is_some());
    }
    let no_ui = dispatch(
        &state,
        "ui.update",
        json!({"operation":"read"}),
        test_actor(),
    )
    .await
    .error
    .unwrap();
    assert_eq!(no_ui.code, error_codes::NO_UI_CLIENT);
    assert!(!no_ui.cause.is_empty() && no_ui.suggested_action.is_some());
    for operation in ["install", "download", "restart", "apply"] {
        let result = dispatch(
            &state,
            "ui.update",
            json!({"operation":operation}),
            test_actor(),
        )
        .await;
        let error = result.error.expect("unsupported operation must be refused");
        assert!(!error.cause.is_empty());
        assert!(error
            .suggested_action
            .unwrap()
            .contains("Install & restart"));
    }
    let removed = dispatch(
        &state,
        "ui.update",
        json!({"operation":"set_check_on_launch", "value":false}),
        test_actor(),
    )
    .await
    .error
    .unwrap();
    assert_eq!(removed.code, error_codes::INVALID_ARGS);
    assert!(removed.cause.contains("cannot change whether"));
    assert_eq!(
        removed.suggested_action.as_deref(),
        Some("Ask the person to change Settings > Storage & privacy > Check for app updates automatically.")
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client_id = state
        .ui_bridge
        .register_with_identity(tx, Some(&"a".repeat(64)));
    for args in [json!({"operation":"read"}), json!({"operation":"check"})] {
        let worker_state = state.clone();
        let requested = args.clone();
        let worker =
            tokio::spawn(
                async move { dispatch(&worker_state, "ui.update", args, test_actor()).await },
            );
        let outbound: Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        assert_eq!(outbound["verb"], "ui.update");
        assert_eq!(outbound["args"], requested);
        let request_id = outbound["request_id"].as_u64().unwrap();
        assert!(state.ui_bridge.resolve(client_id, json!({"type":"ui_command_result", "request_id":request_id, "verb":"ui.update", "applied":true, "changed":false, "update":{"current":"1"}, "state":{}})));
        assert_eq!(
            worker.await.unwrap().result.unwrap()["update"]["current"],
            "1"
        );
    }
}

#[tokio::test]
async fn ui_update_preserves_browser_refusals() {
    let state = AppState::new();
    let (tx, mut rx) = mpsc::unbounded_channel();
    state.ui_bridge.register(tx);
    for args in [json!({"operation":"read"}), json!({"operation":"check"})] {
        let error = dispatch(&state, "ui.update", args, test_actor())
            .await
            .error
            .unwrap();
        assert_eq!(error.code, error_codes::NO_UI_CLIENT);
        assert!(error.message.contains("desktop app"));
        assert!(error.cause.contains("No desktop window is registered"));
        let action = error.suggested_action.expect("retry guidance");
        assert!(action.contains("Wait a moment") && action.contains("About page"));
        assert!(rx.try_recv().is_err());
    }
}
