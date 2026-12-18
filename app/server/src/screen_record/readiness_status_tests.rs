use super::*;

#[tokio::test]
async fn ordinary_take_status_waits_for_the_backend_before_pause_is_enabled() {
    let _lock = super::capture_test_lock().lock().await;
    let project = tempfile::tempdir().unwrap();
    let capture_id = "cap_pause_status_ordinary";
    let control = CaptureSessionControl::new(None, false, false, false);
    control.enable_pause(false).unwrap();
    let _reservation = capture_registry::reserve_capture_after_preview_release(
        capture_id.to_owned(),
        control,
        Some(project.path().to_path_buf()),
        || Ok(()),
    )
    .unwrap();
    let result = readiness_status_handler(json!({ "capture_id": capture_id }))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(result["pause"]["enabled"], false);
    assert_eq!(result["pause"]["state"], "idle");
    assert_eq!(
        result["pause"]["reason"],
        "The recording is still starting. Wait for its first frame."
    );
}

#[tokio::test]
async fn status_requires_a_delivered_frame_and_never_admits_a_terminal_capture() {
    let _capture_lock = super::capture_test_lock().lock().await;
    let project_root = tempfile::tempdir().expect("test project root");
    let capture_id = format!("cap_readiness_{}", std::process::id());
    let control = CaptureSessionControl::new(None, true, true, false);
    let readiness = control.readiness();
    let reservation = super::capture_registry::reserve_capture_after_preview_release(
        capture_id.clone(),
        control.clone(),
        Some(project_root.path().to_path_buf()),
        || Ok(()),
    )
    .unwrap();

    let pending = readiness_status_handler(json!({"capture_id": capture_id}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(pending["state"], "awaiting_first_screen_frame");
    assert_eq!(pending["ready"], false);
    assert_eq!(pending["terminal"], false);
    assert_eq!(pending["source_lifecycle"]["state"], "unavailable");
    assert_eq!(pending["controller_placement"]["state"], "unavailable");
    assert!(pending["controller_placement"]["reason"]
        .as_str()
        .is_some_and(|reason| !reason.is_empty()));
    assert_eq!(
        pending["audio_meters"]["microphone"]["state"],
        "awaiting_samples"
    );
    assert_eq!(
        pending["audio_meters"]["system_audio"]["state"],
        if cfg!(target_os = "macos") {
            "unavailable"
        } else {
            "awaiting_samples"
        }
    );

    assert_eq!(pending["input_hook"]["state"], "unobserved");
    readiness.publish_input_hook_startup(record_capture::InputHookStartup {
        state: record_capture::InputHookStartupState::Unavailable,
        backend: record_capture::InputHookBackend::RdevinWindows,
        reason: Some(record_capture::InputHookStartupReason::StartupFailed),
        capture_keys: true,
    });
    readiness.mark_first_screen_frame_delivered();
    let ready = readiness_status_handler(json!({"capture_id": capture_id}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(ready["state"], "ready");
    assert_eq!(ready["ready"], true);
    assert_eq!(ready["input_hook"]["state"], "unavailable");
    assert_eq!(ready["input_hook"]["capture_keys"], true);
    assert_eq!(ready["terminal"], false);
    assert_eq!(ready["source_lifecycle"]["state"], "unavailable");

    control.terminalize().unwrap();
    let terminal = readiness_status_handler(json!({"capture_id": capture_id}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(terminal["state"], "terminal_after_first_screen_frame");
    assert_eq!(terminal["ready"], false);
    assert_eq!(terminal["terminal"], true);
    assert_eq!(terminal["source_lifecycle"]["state"], "unavailable");
    assert!(terminal["source_lifecycle"]["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("does not expose")));
    assert_eq!(terminal["audio_meters"]["microphone"]["state"], "stopped");
    assert_eq!(
        terminal["audio_meters"]["system_audio"]["state"],
        if cfg!(target_os = "macos") {
            "unavailable"
        } else {
            "stopped"
        }
    );

    drop(reservation);
    let missing = readiness_status_handler(json!({"capture_id": capture_id}))
        .await
        .unwrap_err();
    assert_eq!(missing.code, error_codes::NOT_FOUND);
}

#[tokio::test]
async fn status_reports_only_an_armed_unexpected_source_close_as_source_loss() {
    let _capture_lock = super::capture_test_lock().lock().await;
    let project_root = tempfile::tempdir().expect("test project root");
    let capture_id = format!("cap_source_loss_{}", std::process::id());
    let control = CaptureSessionControl::new(None, false, false, false);
    let source = control.source_lifecycle();
    let readiness = control.readiness();
    let reservation = super::capture_registry::reserve_capture_after_preview_release(
        capture_id.clone(),
        control,
        Some(project_root.path().to_path_buf()),
        || Ok(()),
    )
    .unwrap();

    source.arm_initial_selected_source("native selected-window close callback is armed.");
    readiness.mark_first_screen_frame_delivered();
    assert!(source.selected_source_closed("selected window closed."));

    let lost = readiness_status_handler(json!({"capture_id": capture_id}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(lost["source_lifecycle"]["state"], "source_lost");
    assert_eq!(lost["ready"], false);
    assert_eq!(lost["terminal"], true);
    assert_eq!(lost["state"], "terminal_after_first_screen_frame");
    drop(reservation);
}
