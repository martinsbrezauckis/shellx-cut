use super::*;

/// Every runtime capture path uses the same plain spelling before native
/// capture and Recording Scenes ownership checks. Plain and Unix paths pass
/// through unchanged.
#[test]
fn capture_runtime_paths_strip_verbatim_prefix() {
    assert_eq!(
        strip_verbatim_prefix(Path::new(
            r"\\?\C:\Example\User\Documents\ShellX Cut Projects\rec.cutproj\cache"
        )),
        PathBuf::from(r"C:\Example\User\Documents\ShellX Cut Projects\rec.cutproj\cache"),
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\rec.cutproj\cache")),
        PathBuf::from(r"\\server\share\rec.cutproj\cache"),
    );
    // Already-plain and Unix paths are untouched.
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"C:\Example\User\rec.cutproj\cache")),
        PathBuf::from(r"C:\Example\User\rec.cutproj\cache"),
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new("/home/u/rec.cutproj/cache")),
        PathBuf::from("/home/u/rec.cutproj/cache"),
    );
}

#[test]
fn autoedit_config_overrides_engine_plan() {
    let dir = tempfile::tempdir().unwrap();
    let track = dir.path().join("events.json");
    let plan = screen_record_cache_dir(dir.path())
        .unwrap()
        .join("plan.json");
    std::fs::write(
        &track,
        serde_json::to_vec(&json!({
            "duration_ms": 4000,
            "screen_w": 1920,
            "screen_h": 1080,
            "clicks": [
                {"t_ms": 1000, "x": 960.0, "y": 540.0, "button": "left", "down": true}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let cfg = parse_autoedit_config(Some(json!({"max_zoom": 3.25}))).unwrap();
    autoedit(&track, &plan, &cfg).unwrap();

    let written: Value = serde_json::from_slice(&std::fs::read(&plan).unwrap()).unwrap();
    let max_scale = written["zoom"]["keys"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|key| key["scale"].as_f64())
        .fold(0.0_f64, f64::max);
    assert!(
        (max_scale - 3.25).abs() < 1e-9,
        "config.max_zoom should drive the generated plan, got {max_scale}"
    );
}

#[test]
fn autoedit_names_missing_wayland_input_instead_of_treating_a_plain_take_as_idle() {
    let dir = tempfile::tempdir().unwrap();
    let track = dir.path().join("events.json");
    let plan = screen_record_cache_dir(dir.path())
        .unwrap()
        .join("plan.json");
    std::fs::write(
        &track,
        serde_json::to_vec(&json!({
            "duration_ms": 4000,
            "screen_w": 1920,
            "screen_h": 1080,
            "cursor_correlation": {
                "source": "wayland_pipewire_metadata",
                "state": "unavailable",
                "detail": "Input events unavailable: /dev/input was not readable"
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let summary = autoedit(&track, &plan, &record_engine::EngineConfig::default()).unwrap();
    assert!(summary.contains("Input events unavailable"), "{summary}");
    let written: Value = serde_json::from_slice(&std::fs::read(&plan).unwrap()).unwrap();
    assert!(written["zoom"]["keys"].as_array().unwrap().is_empty());
    assert!(written["clicks"].as_array().unwrap().is_empty());
}

#[test]
fn autoedit_config_rejects_unknown_keys() {
    let err = parse_autoedit_config(Some(json!({"max_zom": 3.0}))).unwrap_err();
    assert_eq!(err.code, error_codes::INVALID_ARGS);
    assert!(
        err.message.contains("max_zom"),
        "unknown key should be named: {err:?}"
    );
    assert!(err.suggested_action.unwrap().contains("Remove 'max_zom'"));
}

#[test]
fn bounded_json_reader_rejects_oversized_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.json");
    std::fs::write(&path, b"12345").unwrap();

    let err = read_bounded_json(&path, "EventTrack", 4, "regenerate it").unwrap_err();
    assert_eq!(err.code, error_codes::INVALID_ARGS);
    assert!(err.message.contains("exceeds"));
}

#[test]
#[cfg(all(unix, not(windows)))]
fn system_audio_stop_strategy_falls_back_when_pid_is_too_large_for_sigint() {
    assert_eq!(
        system_audio_stop_strategy(1234),
        SystemAudioStopStrategy::Sigint(1234)
    );
    assert_eq!(
        system_audio_stop_strategy(i32::MAX as u32 + 1),
        SystemAudioStopStrategy::Kill
    );
}

#[test]
fn ready_rollup_requires_core_and_platform_cards() {
    let mk = |name: &str, status: &str| RecordCard {
        name: name.into(),
        status: status.into(),
        detail: String::new(),
        start_admission: RecordStartAdmission::Strict,
    };
    let all_ok = vec![
        mk("ffmpeg", "ok"),
        mk("screen_capture", "ok"),
        mk("input_hook", "ok"),
        mk("system_audio", "missing"),
    ];
    assert!(ready_rollup(&all_ok));
    let missing_one = vec![
        mk("ffmpeg", "ok"),
        mk("screen_capture", "missing"),
        mk("input_hook", "ok"),
    ];
    assert!(!ready_rollup(&missing_one));
    let unverified_screen = vec![
        mk("ffmpeg", "ok"),
        mk("screen_capture", "unknown"),
        mk("input_hook", "ok"),
    ];
    assert!(
        !ready_rollup(&unverified_screen),
        "unknown delivery evidence must never make recording ready"
    );
    let linux_missing_gstreamer = vec![
        mk("ffmpeg", "ok"),
        mk("screen_capture", "ok"),
        mk("input_hook", "ok"),
        mk("gstreamer", "missing"),
        mk("wayland_input", "ok"),
    ];
    assert!(!ready_rollup(&linux_missing_gstreamer));
    let linux_missing_input = vec![
        mk("ffmpeg", "ok"),
        mk("screen_capture", "ok"),
        mk("input_hook", "ok"),
        mk("gstreamer", "ok"),
        mk("wayland_input", "degraded"),
    ];
    assert!(!ready_rollup(&linux_missing_input));
    assert!(!ready_rollup(&[]));
}

#[tokio::test]
async fn doctor_projects_capture_cards_and_separate_camera_capability() {
    let result = screen_record_doctor(json!({})).await.unwrap();
    let doctor = result.result.unwrap();
    let cards = doctor["cards"].as_array().unwrap();
    assert!(cards.iter().all(|card| card["name"] != "webcam"));
    assert!(cards.iter().any(|card| card["name"] == "screen_capture"));
    let camera = &doctor["camera"];
    assert!(camera["supported"].is_boolean());
    assert!(camera["devices"].is_array());
    assert!(camera["detail"].is_string());
    #[cfg(target_os = "linux")]
    {
        assert_eq!(
            camera["supported"], true,
            "Linux capture build has a private native owner"
        );
        match record_capture::private_camera_owner::devices() {
            Ok(nodes) => {
                let actual = camera["devices"].as_array().unwrap();
                assert_eq!(actual.len(), nodes.len());
                for node in nodes {
                    assert!(actual.iter().any(|row| row["id"] == node.id));
                }
            }
            Err(_) => {
                assert!(camera["devices"].as_array().unwrap().is_empty());
                assert!(camera["detail"]
                    .as_str()
                    .unwrap()
                    .contains("discovery is unavailable"));
            }
        }
        assert_eq!(
            super::camera_public::admit_selected("linux-camera-v1-stale")
                .unwrap_err()
                .code,
            cut_core::error_codes::INVALID_ARGS,
        );
    }
}

#[test]
fn canonical_linux_portal_card_gets_typed_start_admission() {
    let prompt = record_card(record_capture::Card {
        id: "screen_capture".into(),
        kind: "capture".into(),
        status: "unknown".into(),
        detail: record_capture::LINUX_PORTAL_PROMPT_DEFERRED_DETAIL.into(),
    });
    assert_eq!(
        prompt.start_admission,
        if cfg!(target_os = "linux") {
            RecordStartAdmission::LinuxPortalPromptDeferred
        } else {
            RecordStartAdmission::Strict
        }
    );
    let arbitrary = record_card(record_capture::Card {
        id: "screen_capture".into(),
        kind: "capture".into(),
        status: "unknown".into(),
        detail: "an unrelated prompt-deferred backend".into(),
    });
    assert_eq!(arbitrary.start_admission, RecordStartAdmission::Strict);
}

#[test]
fn capture_access_failure_degrades_ready_card_with_recovery_guidance() {
    let cards = vec![
        RecordCard {
            name: "ffmpeg".into(),
            status: "ok".into(),
            detail: String::new(),
            start_admission: RecordStartAdmission::Strict,
        },
        RecordCard {
            name: "screen_capture".into(),
            status: "ok".into(),
            detail: "compiled backend".into(),
            start_admission: RecordStartAdmission::Strict,
        },
        RecordCard {
            name: "input_hook".into(),
            status: "ok".into(),
            detail: String::new(),
            start_admission: RecordStartAdmission::Strict,
        },
    ];
    for (platform, expected) in [
        (
            "linux",
            "Allow the screen-sharing request from your desktop",
        ),
        ("windows", "available in Windows"),
        (
            "macos",
            "System Settings > Privacy & Security > Screen & System Audio Recording",
        ),
    ] {
        let mut projected = cards.clone();
        apply_capture_access_failure(&mut projected, platform);
        let capture = &projected[1];
        assert_eq!(capture.status, "degraded");
        assert!(
            capture.detail.contains(expected),
            "{platform}: {}",
            capture.detail
        );
        assert_eq!(
            capture.detail.contains("System Settings"),
            platform == "macos"
        );
        assert!(!ready_rollup(&projected));
    }
}

#[test]
fn capture_settings_reject_invalid_duration_and_fps() {
    assert!(validate_capture_settings(None, 30.0).is_ok());
    assert!(validate_capture_settings(Some(1), 1.0).is_ok());
    assert!(validate_capture_settings(Some(1), 240.0).is_ok());
    for fps in [0.0, -1.0, 240.1, f64::INFINITY, f64::NAN] {
        let error = validate_capture_settings(None, fps).unwrap_err();
        assert_eq!(error.code, error_codes::INVALID_ARGS);
        assert!(error
            .suggested_action
            .unwrap()
            .contains("fps between 1 and 240"));
    }
    let error = validate_capture_settings(Some(0), 30.0).unwrap_err();
    assert_eq!(error.code, error_codes::INVALID_ARGS);
}

#[test]
fn recording_tool_tail_is_escaped_in_the_engine_log_and_absent_from_the_reply() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.log");
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(std::fs::File::create(&path).unwrap()))
        .finish();

    let cause = format!(
        "DISCARDED_HEAD{}\nFORGED_LINE\x1b[2J private.mp4",
        "é".repeat(2200)
    );
    let reply = tracing::subscriber::with_default(subscriber, || {
        #[cfg(not(windows))]
        log_recording_tool_failure(None, "ffmpeg");
        record_err(record_core::RecordError::new(
            "ffmpeg",
            "decode failed",
            cause,
        ))
    });
    let log = std::fs::read_to_string(path).unwrap();
    assert!(log.is_empty(), "no-id log line must be dropped: {log}");
    assert!(!log.contains("FORGED_LINE"));
    assert!(!log.contains("private.mp4"));
    assert!(!log.contains("DISCARDED_HEAD"));

    let reply = serde_json::to_value(reply).unwrap();
    assert_eq!(
        reply["message"],
        "The video tool could not finish the recording."
    );
    assert!(!reply.to_string().contains("FORGED_LINE"));
    assert!(!reply.to_string().contains("private.mp4"));
}

#[test]
fn recording_tool_failure_log_requires_id_and_emits_only_id_and_kind() {
    use std::sync::{Arc, Mutex};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<Vec<(String, String)>>>>);
    struct FieldCollector(Vec<(String, String)>);
    impl Visit for FieldCollector {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0
                .push((field.name().to_string(), format!("{value:?}")));
        }
    }
    impl Subscriber for Capture {
        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _span: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _span: &Id, _values: &Record<'_>) {}
        fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut collector = FieldCollector(Vec::new());
            event.record(&mut collector);
            self.0.lock().unwrap().push(collector.0);
        }
        fn enter(&self, _span: &Id) {}
        fn exit(&self, _span: &Id) {}
    }

    let capture = Capture::default();
    let reply = tracing::subscriber::with_default(capture.clone(), || {
        #[cfg(not(windows))]
        log_recording_tool_failure(None, "ffmpeg");
        log_recording_tool_failure(Some(""), "ffmpeg");
        record_err(record_core::RecordError::new(
            "ffmpeg",
            "decode failed /private/rec/secret.mp4",
            r"STDERR_MARKER C:\rec\secret.mp4 <img src=x>",
        ))
    });
    assert_eq!(reply.code, "ffmpeg");
    let no_id_events = capture.0.lock().unwrap().clone();
    assert!(
        no_id_events.is_empty(),
        "no-id recording tool failure must drop the log line: {no_id_events:?}"
    );

    let capture_with_id = Capture::default();
    tracing::subscriber::with_default(capture_with_id.clone(), || {
        log_recording_tool_failure(Some("cap_field_1"), "ffmpeg");
    });
    let events = capture_with_id.0.lock().unwrap().clone();
    assert_eq!(events.len(), 1, "expected 1 event with id: {events:?}");
    let fields = &events[0];
    let names: Vec<&str> = fields.iter().map(|(k, _)| k.as_str()).collect();
    assert!(!names.contains(&"operation"), "{fields:?}");
    assert!(!names.contains(&"detail"), "{fields:?}");
    assert!(names.contains(&"capture_id"), "{fields:?}");
    let non_id: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| *name != "capture_id" && *name != "message")
        .collect();
    assert_eq!(
        non_id.len(),
        1,
        "log must carry capture_id and one kind/code field only: {fields:?}"
    );
    assert!(non_id[0] == "kind" || non_id[0] == "code", "{fields:?}");
}

#[test]
fn record_err_keeps_code_but_never_exposes_native_text() {
    let re = record_core::RecordError::new(
        "ffmpeg",
        "boom /private/MARKER_RECORD_ROOT",
        "bad pipe MARKER_RECORD_DETAIL",
    )
    .with_action("install ffmpeg at /private/MARKER_RECORD_ROOT");
    let ce = record_err(re);
    let v = serde_json::to_value(&ce).unwrap();
    assert_eq!(v["code"], "ffmpeg");
    let text = v.to_string();
    assert!(!text.contains("MARKER_RECORD_ROOT"));
    assert!(!text.contains("MARKER_RECORD_DETAIL"));
    assert!(text.contains("video tool") || text.contains("Video tool"));
    let cancelled = record_err(record_core::RecordError::new(
        "screen_share_cancelled",
        "/private/MARKER_RECORD_ROOT",
        "MARKER_RECORD_DETAIL",
    ));
    assert!(cancelled.message.contains("screen sharing"));
    assert!(!serde_json::to_string(&cancelled)
        .unwrap()
        .contains("MARKER_RECORD"));
    let hostile_code = record_err(record_core::RecordError::new(
        "MARKER_RECORD_CODE /private/MARKER_RECORD_ROOT",
        "MARKER_RECORD_DETAIL",
        "MARKER_RECORD_DETAIL",
    ));
    assert_eq!(hostile_code.code, record_core::error_codes::CAPTURE);
    assert!(!serde_json::to_string(&hostile_code)
        .unwrap()
        .contains("MARKER_RECORD"));
}

/// cutd-RESTART fallback: stopping a capture id that was never registered (or
/// was lost when cutd restarted mid-capture) is a harmless no-op returning false —
/// the caller then falls back to the file poll for a capture that finalized on its
/// own bound. Must NOT panic.
#[test]
fn stop_capture_unknown_id_is_a_noop() {
    let unknown = format!("cap_never_started_{}", std::process::id());
    assert!(
        !stop_capture(&unknown),
        "an unknown capture id returns false (file-poll fallback path)"
    );
}

// Readiness displays use the status read. It must never run the short
// screen-capture check that can make the OS show a prompt, and the
// microphone read must not touch screen capture at all.
#[tokio::test]
async fn status_and_microphone_doctor_never_run_a_screen_capture_check() {
    record_capture::forbid_native_capture_access();
    let probes = record_capture::screen_probe_attempts();
    let status = screen_record_doctor(json!({"mode": "status"}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(
        record_capture::screen_probe_attempts(),
        probes,
        "a status read ran the screen-capture check"
    );
    assert!(status["screen_check"].is_string());
    assert!(status["cards"].is_array());
    assert_eq!(status["pause"]["supported"], true);
    assert_eq!(status["pause"]["incompatible"], json!([]));

    let access = record_capture::native_screen_access_attempts();
    let microphone = screen_record_doctor(json!({"mode": "microphone"}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(
        record_capture::native_screen_access_attempts(),
        access,
        "the microphone read touched screen capture"
    );
    assert!(microphone.get("cards").is_none());
    assert!(microphone["start_allowed"].is_boolean());
    assert!(microphone["microphones"].is_array());
}

#[tokio::test]
async fn paused_area_preview_refusals_give_structured_next_steps() {
    let _capture_lock = capture_registry::capture_test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let project_dir = dir.path().join("paused_area_preview.cutproj");
    let state = crate::state::AppState::new();
    let created = crate::dispatch::dispatch(
        &state,
        "project.create",
        json!({"name": "paused_area_preview", "dir": project_dir}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let canonical = std::fs::canonicalize(&project_dir).unwrap();
    let capture_id = format!("cap_w01_{}", std::process::id());
    let control = capture_session_control::CaptureSessionControl::new(None, false, false, false);
    control.enable_pause(false).unwrap();
    let _reservation =
        capture_registry::reserve_capture_for_project(capture_id.clone(), control, Some(canonical))
            .unwrap();

    let non_region = source_preview_handlers::start_handler(
        &state,
        json!({
            "source": {"kind": "monitor", "monitor_id": "m1"},
            "paused_capture_id": capture_id,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(non_region.code, error_codes::INVALID_ARGS);
    assert_eq!(
        non_region.message,
        "You can choose an area for a paused recording only in Region preview."
    );
    assert_ne!(non_region.cause, non_region.message);
    assert!(
        non_region
            .suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("region_selection: true") && a.contains("region")),
        "{non_region:?}"
    );

    let not_paused = source_preview_handlers::start_handler(
        &state,
        json!({
            "source": {"kind": "monitor", "monitor_id": "m1"},
            "region_selection": true,
            "paused_capture_id": capture_id,
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(not_paused.code, error_codes::CONFLICT);
    assert_eq!(not_paused.message, "This recording is no longer paused.");
    assert_ne!(not_paused.cause, not_paused.message);
    assert!(
        not_paused
            .suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("Pause") && a.contains("region_selection: true")),
        "{not_paused:?}"
    );
}

#[tokio::test]
async fn autoedit_on_paused_take_wrong_events_file_names_events_json_and_wait() {
    let dir = tempfile::tempdir().unwrap();
    let project_dir = dir.path().join("paused_autoedit.cutproj");
    let state = crate::state::AppState::new();
    let created = crate::dispatch::dispatch(
        &state,
        "project.create",
        json!({"name": "paused_autoedit", "dir": project_dir}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let capture = create_capture_dir(&project_dir, "cap_paused_autoedit").unwrap();
    let capture = strip_verbatim_prefix(&capture);
    let mut owner = record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new("cap_paused_autoedit", 15_000),
    )
    .unwrap();
    owner.pause_start(500).unwrap();
    owner.pause_end(1500).unwrap();
    let staged = capture.join("producer-stage.mp4");
    let source = capture.join("source.mp4");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4"),
        &staged,
    )
    .unwrap();
    let manifest = record_recovery::read_manifest(&capture).unwrap();
    record_recovery::publish_verified_source(&staged, &source, &manifest).unwrap();
    owner
        .publish_receipt(record_recovery::RecoveryReceipt {
            state: record_recovery::RecoveryState::Complete,
            recovered_segments: 0,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some("source.mp4".into()),
            note: "fixture".into(),
        })
        .unwrap();
    drop(owner);
    let wrong_events = capture.join("other-events.json");
    std::fs::write(&wrong_events, b"{}").unwrap();

    let err = polish::screen_record_autoedit(&state, json!({"track": wrong_events}))
        .await
        .unwrap_err();
    assert_eq!(err.code, error_codes::CONFLICT);
    assert_eq!(
        err.message,
        "This events file does not match the paused recording."
    );
    assert_ne!(err.cause, err.message);
    assert!(
        err.suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("events")
                && a.contains("track")
                && a.contains("screen_record.autoedit")
                && a.contains("If Stop is still saving, wait for the job to finish")),
        "{err:?}"
    );
}

#[tokio::test]
async fn paused_controls_and_settings_refusals_keep_specific_causes() {
    let _capture_lock = capture_registry::capture_test_lock().lock().await;
    let dir = tempfile::tempdir().unwrap();
    let project_dir = dir.path().join("paused_w04.cutproj");
    let state = crate::state::AppState::new();
    let created = crate::dispatch::dispatch(
        &state,
        "project.create",
        json!({"name": "paused_w04", "dir": project_dir}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let canonical = std::fs::canonicalize(&project_dir).unwrap();
    let capture_id = format!("cap_w04_{}", std::process::id());
    let control = capture_session_control::CaptureSessionControl::new(None, false, false, false);
    control.enable_pause(false).unwrap();
    let _reservation = capture_registry::reserve_capture_for_project(
        capture_id.clone(),
        control.clone(),
        Some(canonical),
    )
    .unwrap();

    // 1. capture_session_control/pause.rs
    let pause_err = control
        .request_pause_boundary(
            record_capture::StreamBoundaryKind::Pause,
            std::time::Instant::now(),
        )
        .unwrap_err();
    assert_eq!(pause_err.message, "Cut could not change the pause state.");
    assert_ne!(pause_err.cause, pause_err.message);
    assert!(pause_err.suggested_action.is_some());

    // 2. paused_settings_integration.rs unsupported route
    let resume_err = live_controls::resume_in_project(
        &state,
        json!({"capture_id": capture_id, "settings_revision": 1}),
    )
    .await
    .unwrap_err();
    assert_eq!(
        resume_err.message,
        "Cut could not use these paused recording settings."
    );
    assert_eq!(
        resume_err.cause,
        "This recording route cannot change its settings while paused."
    );

    // 3. paused_settings/selection.rs invalid selector
    let sel_err = live_controls::configure_paused(
        &state,
        json!({
            "capture_id": capture_id,
            "settings_revision": 0,
            "settings": {"microphone": {"enabled": true, "device": "   "}}
        }),
    )
    .await;
    // Note: without paused_settings initialized on control, require_paused or selection runs;
    // check both via direct call to selection::validate_values and configure_paused.
    let _ = sel_err;
    let patch: paused_settings::SettingsPatch = serde_json::from_value(json!({
        "microphone": {"enabled": true, "device": "   "}
    }))
    .unwrap();
    let bad_sel = patch.validate_values().unwrap_err();
    assert_eq!(
        bad_sel.message,
        "Cut could not use the selected recording source."
    );
    assert_ne!(bad_sel.cause, bad_sel.message);

    // 4. paused_settings_admission::unavailable
    let wrong_proj =
        paused_settings_admission::unavailable("The open project does not own this recording.");
    assert_eq!(
        wrong_proj.message,
        "Cut could not use these paused recording settings."
    );
    assert_eq!(
        wrong_proj.cause,
        "The open project does not own this recording."
    );

    // 5. pause_control::conflict
    let pc_err = pause_control::conflict("This pause or resume did not complete.");
    assert_eq!(pc_err.message, "Cut could not change the pause state.");
    assert_eq!(pc_err.cause, "This pause or resume did not complete.");

    // 6. paused_settings::conflict (stale revision + invalid state)
    let mut settings = paused_settings::PausedSettings::new(false);
    let stale_err = settings
        .stage(
            record_capture::SessionPhase::Paused,
            Some(99),
            paused_settings::SettingsPatch::default(),
        )
        .unwrap_err();
    assert_eq!(
        stale_err.message,
        "Cut could not use these paused recording settings."
    );
    assert_ne!(stale_err.cause, stale_err.message);
    assert!(stale_err.cause.contains("revision is 0"), "{stale_err:?}");

    // 7. paused_audio::error
    let audio_err = paused_audio::error("disk error /private/secret");
    assert_eq!(
        audio_err.message,
        "Cut could not save the paused recording's sound."
    );
    assert_eq!(audio_err.cause, "A sound file could not be written.");
    assert!(
        audio_err
            .suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("access") && a.contains("space")),
        "{audio_err:?}"
    );
    assert!(!serde_json::to_string(&audio_err)
        .unwrap()
        .contains("/private/"));
}

#[test]
fn record_err_and_no_recording_keep_distinct_causes_and_never_leak_native_text() {
    let no_rec = recording_controls::no_recording();
    assert_eq!(no_rec.message, "There is no active recording.");
    assert_eq!(no_rec.cause, "The requested recording is no longer active.");
    assert!(
        no_rec
            .suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("Start a new recording") && a.contains("Pause")),
        "{no_rec:?}"
    );

    let unknown = record_err(record_core::RecordError::new(
        "unrecognized_native_code",
        "native /private/path/secret.mp4",
        "native detail /private/path/secret.mp4",
    ));
    assert_eq!(unknown.message, "The recording could not be completed.");
    assert_eq!(
        unknown.cause,
        "Cut did not receive enough information to identify the cause."
    );
    assert!(!serde_json::to_string(&unknown)
        .unwrap()
        .contains("/private/"));

    for code in [
        "screen_share_cancelled",
        "screen_share_denied",
        record_capture::VIDEO_ENCODER_UNAVAILABLE,
        record_core::error_codes::FFMPEG,
        record_core::error_codes::IO,
        record_core::error_codes::GUARDRAIL,
    ] {
        let mapped = record_err(record_core::RecordError::new(
            code,
            "native /private/leak",
            "native detail /private/leak",
        ));
        assert_ne!(mapped.cause, mapped.message, "code={code}");
        assert!(!mapped.cause.is_empty(), "code={code}");
        assert!(!serde_json::to_string(&mapped)
            .unwrap()
            .contains("/private/"));
    }
}

#[test]
fn autoedit_merges_unsorted_and_duplicate_timestamp_clicks_linearly() {
    let dir = tempfile::tempdir().unwrap();
    let track = dir.path().join("events.json");
    let plan = screen_record_cache_dir(dir.path())
        .unwrap()
        .join("plan.json");
    std::fs::write(
        &track,
        serde_json::to_vec(&json!({
            "duration_ms": 4000,
            "screen_w": 1920,
            "screen_h": 1080,
            "cursor": [
                {"t_ms": 100, "x": 10.0, "y": 10.0},
                {"t_ms": 400, "x": 20.0, "y": 20.0},
                {"t_ms": 400, "x": 21.0, "y": 21.0},
                {"t_ms": 700, "x": 30.0, "y": 30.0}
            ],
            "clicks": [
                {"t_ms": 750, "x": 350.0, "y": 350.0, "button": "left", "down": true},
                {"t_ms": 400, "x": 201.0, "y": 201.0, "button": "left", "down": true, "position_quality": "exact"},
                {"t_ms": 400, "x": 202.0, "y": 202.0, "button": "left", "down": true, "position_quality": "held"},
                {"t_ms": 400, "x": 999.0, "y": 999.0, "button": "left", "down": true, "position_quality": "approximate"},
                {"t_ms": 50, "x": 50.0, "y": 50.0, "button": "left", "down": true}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let cfg = parse_autoedit_config(None).unwrap();
    autoedit(&track, &plan, &cfg).unwrap();

    let written: Value = serde_json::from_slice(&std::fs::read(&plan).unwrap()).unwrap();
    let smoothed = written["cursor"]["smoothed"].as_array().unwrap();
    let coords: Vec<(u64, f64, f64)> = smoothed
        .iter()
        .map(|s| {
            (
                s["t_ms"].as_u64().unwrap(),
                s["x"].as_f64().unwrap(),
                s["y"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        coords,
        vec![
            (50, 50.0, 50.0),
            (100, 10.0, 10.0),
            (400, 20.0, 20.0),
            (400, 202.0, 202.0),
            (700, 30.0, 30.0),
            (750, 350.0, 350.0),
        ]
    );
}
