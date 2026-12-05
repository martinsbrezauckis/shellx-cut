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
        log_recording_tool_failure("decode failed", &cause);
        record_err(record_core::RecordError::new(
            "ffmpeg",
            "decode failed",
            cause,
        ))
    });
    let log = std::fs::read_to_string(path).unwrap();
    assert_eq!(log.lines().count(), 1);
    assert!(log.contains(r"\nFORGED_LINE\u{1b}[2J private.mp4"));
    assert!(!log.contains("DISCARDED_HEAD"));
    assert!(log.len() < 4500);

    let reply = serde_json::to_value(reply).unwrap();
    assert_eq!(
        reply["message"],
        "The video tool could not finish the recording."
    );
    assert!(!reply.to_string().contains("FORGED_LINE"));
    assert!(!reply.to_string().contains("private.mp4"));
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
