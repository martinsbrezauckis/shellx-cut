use super::super::screen_record_handlers::{
    open_recording_project, read_recording_project, stop_timeout_error, write_events_file,
};
use super::super::{dispatch, screen_record_polish_subverb_error};
use super::test_actor;
use crate::output_paths::resolve_existing_project_file;
use crate::state::AppState;
use cut_core::{error_codes, CutError, VerbResult};
use serde_json::json;

#[tokio::test]
async fn two_stop_autoedits_keep_the_first_returned_plan() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("stop_takes.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"stop_takes", "dir":project_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let cache = crate::screen_record::screen_record_cache_dir(&project_dir).unwrap();
    let mut returned = Vec::new();
    for (capture_id, click_x) in [("stop-first", 40.0), ("stop-second", 240.0)] {
        let capture_dir = cache.join(capture_id);
        std::fs::create_dir_all(&capture_dir).unwrap();
        let source = capture_dir.join("source.mp4");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(
            capture_dir.join("project.json"),
            serde_json::to_vec(&json!({
                "source_video": source,
                "settings": {"fps": 30.0},
                "events": {
                    "duration_ms": 3000, "screen_w": 320, "screen_h": 180,
                    "monitors": [], "cursor": [], "scrolls": [], "keys": [],
                    "clicks": [{"t_ms": 1000, "x": click_x, "y": 90.0,
                                "button": "left", "down": true}]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let stopped = dispatch(
            &state,
            "screen_record.stop",
            json!({"capture_id": capture_id, "autoedit": true}),
            test_actor(),
        )
        .await;
        assert!(stopped.ok, "{:?}", stopped.error);
        let path = std::path::PathBuf::from(stopped.result.unwrap()["plan"].as_str().unwrap());
        returned.push((path.clone(), std::fs::read(path).unwrap()));
    }
    assert_ne!(returned[0].0, returned[1].0);
    assert_ne!(returned[0].1, returned[1].1);
    assert_eq!(std::fs::read(&returned[0].0).unwrap(), returned[0].1);
}

#[tokio::test]
async fn autoedit_retains_each_take_and_changed_options_in_one_project() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("take_plans.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"take_plans", "dir":project_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let cache = crate::screen_record::screen_record_cache_dir(&project_dir).unwrap();

    let mut retained = Vec::new();
    for (capture_id, click_x) in [("first-take", 40.0), ("second-take", 240.0)] {
        let capture_dir = cache.join(capture_id);
        std::fs::create_dir_all(&capture_dir).unwrap();
        let events = capture_dir.join("events.json");
        std::fs::write(
            &events,
            serde_json::to_vec(&json!({
                "duration_ms": 3000, "screen_w": 320, "screen_h": 180,
                "monitors": [], "cursor": [], "scrolls": [], "keys": [],
                "clicks": [{"t_ms": 1000, "x": click_x, "y": 90.0,
                            "button": "left", "down": true}]
            }))
            .unwrap(),
        )
        .unwrap();
        let run = |config: serde_json::Value| {
            dispatch(
                &state,
                "screen_record.autoedit",
                json!({"track": events, "config": config}),
                test_actor(),
            )
        };
        let first = run(json!({"max_zoom": 2.0})).await;
        assert!(first.ok, "{:?}", first.error);
        let result = first.result.unwrap();
        assert!(!result["summary"].as_str().unwrap().contains(".autoedit-"));
        let path = std::path::PathBuf::from(result["plan"].as_str().unwrap());
        let bytes = std::fs::read(&path).unwrap();
        let repeated = run(json!({"max_zoom": 2.0})).await;
        assert!(repeated.ok, "{:?}", repeated.error);
        assert_eq!(repeated.result.unwrap()["plan"], path.display().to_string());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        retained.push((path, bytes));
    }
    assert_ne!(retained[0].0, retained[1].0);
    assert_ne!(retained[0].1, retained[1].1);
    assert_eq!(std::fs::read(&retained[0].0).unwrap(), retained[0].1);

    let changed = dispatch(
        &state,
        "screen_record.autoedit",
        json!({"track": cache.join("first-take/events.json"),
               "config": {"max_zoom": 3.0}}),
        test_actor(),
    )
    .await;
    assert!(changed.ok, "{:?}", changed.error);
    let changed_path = std::path::PathBuf::from(changed.result.unwrap()["plan"].as_str().unwrap());
    assert_ne!(changed_path, retained[0].0);
    assert_eq!(std::fs::read(&retained[0].0).unwrap(), retained[0].1);

    std::fs::write(&changed_path, b"occupied-plan").unwrap();
    let occupied = dispatch(
        &state,
        "screen_record.autoedit",
        json!({"track": cache.join("first-take/events.json"),
               "config": {"max_zoom": 3.0}}),
        test_actor(),
    )
    .await;
    assert!(
        !occupied.ok,
        "a published identity must reject changed bytes"
    );
    let error = occupied.error.as_ref().unwrap();
    assert_eq!(error.code, error_codes::IO);
    let wire = serde_json::to_string(&occupied).unwrap();
    for marker in [
        dir.path().file_name().unwrap(),
        project_dir.file_name().unwrap(),
        changed_path.file_name().unwrap(),
    ] {
        assert!(
            !wire.contains(marker.to_str().unwrap()),
            "Autoedit refusal exposed the plan cache location: {wire}"
        );
    }
    assert_eq!(error.message, "recorder plan cache identity is occupied");
    assert_eq!(
        error.cause,
        "Existing plan bytes differ from the new recording plan."
    );
    assert!(error
        .suggested_action
        .as_deref()
        .unwrap()
        .contains("recording ID"));
    assert_eq!(std::fs::read(&changed_path).unwrap(), b"occupied-plan");
}

#[tokio::test]
async fn recovery_status_is_project_scoped_paginated_and_path_safe() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let missing_project = dispatch(
        &state,
        "screen_record.recovery_status",
        json!({}),
        test_actor(),
    )
    .await;
    assert!(!missing_project.ok);
    assert_eq!(missing_project.error.unwrap().code, error_codes::NO_PROJECT);
    let project_dir = dir.path().join("recovery_status.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"recovery_status","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    for id in ["cap-status-a", "cap-status-b"] {
        let root = crate::screen_record::screen_record_cache_dir(&project_dir)
            .unwrap()
            .join(id);
        let mut owner = record_recovery::ManifestOwner::begin(
            &root,
            record_recovery::CaptureStart::new(id, 15_000),
        )
        .unwrap();
        owner
            .publish_receipt(record_recovery::RecoveryReceipt {
                state: record_recovery::RecoveryState::Complete,
                recovered_segments: 0,
                lost_tail_ms: Some(0),
                lost_tail_lower_bound_ms: 0,
                lost_tail_upper_bound_ms: Some(0),
                audio_first_packet_offset_ms: None,
                source: Some("source.mp4".into()),
                note: "test receipt".into(),
            })
            .unwrap();
        // A finished recording has its video; a receipt naming a file that is
        // absent is a damaged log and is not projected.
        std::fs::write(root.join("source.mp4"), b"finished").unwrap();
    }

    let first = dispatch(
        &state,
        "screen_record.recovery_status",
        json!({"limit": 1}),
        test_actor(),
    )
    .await;
    assert!(first.ok, "{:?}", first.error);
    let first = first.result.unwrap();
    assert_eq!(first["captures"].as_array().unwrap().len(), 1);
    assert_eq!(first["captures"][0]["capture_id"], "cap-status-a");
    assert_eq!(first["captures"][0]["receipt"]["source"], "source.mp4");
    assert_eq!(first["captures"][0]["receipt"]["state"], "complete");
    let cursor = first["next_cursor"].as_str().unwrap();

    let second = dispatch(
        &state,
        "screen_record.recovery_status",
        json!({"after": cursor, "limit": 100}),
        test_actor(),
    )
    .await;
    assert!(second.ok, "{:?}", second.error);
    assert_eq!(
        second.result.unwrap()["captures"][0]["capture_id"],
        "cap-status-b"
    );

    let invalid = dispatch(
        &state,
        "screen_record.recovery_status",
        json!({"after": "../escape"}),
        test_actor(),
    )
    .await;
    assert!(!invalid.ok, "path-like cursor must be rejected");
    assert_eq!(invalid.error.unwrap().code, error_codes::INVALID_ARGS);

    let unknown = dispatch(
        &state,
        "screen_record.recovery_status",
        json!({"after": "cap-status-never"}),
        test_actor(),
    )
    .await;
    assert!(
        !unknown.ok,
        "unknown valid cursor must not silently skip rows"
    );
    assert_eq!(unknown.error.unwrap().code, error_codes::INVALID_ARGS);
}

#[tokio::test]
async fn screen_record_stop_rejects_path_like_capture_id() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("capture_id_guard.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"capture_id_guard","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let r = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": "../escape"}),
        test_actor(),
    )
    .await;

    assert!(
        !r.ok,
        "path-like capture ids must be rejected before filesystem lookup"
    );
    let err = r.error.as_ref().unwrap();
    assert_eq!(err.code, error_codes::INVALID_ARGS);
    assert!(
        err.message.contains("capture_id"),
        "error should name the invalid field: {err:?}"
    );
}

#[tokio::test]
async fn screen_record_studio_event_appends_camera_transform() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("studio_event.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"studio_event","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let capture_id = "cap-studio-event";
    let cap_dir = crate::screen_record::screen_record_cache_dir(&project_dir)
        .unwrap()
        .join(capture_id);
    std::fs::create_dir_all(&cap_dir).unwrap();

    let r = dispatch(
        &state,
        "screen_record.studio_event",
        json!({
            "capture_id": capture_id,
            "event": {
                "t_ms": 1200,
                "source": "camera",
                "kind": "transform",
                "x": 0.72,
                "y": 0.66,
                "size": 0.22,
                "shape": "circle"
            }
        }),
        test_actor(),
    )
    .await;

    assert!(r.ok, "{:?}", r.error);
    let result = r.result.as_ref().unwrap();
    assert_eq!(result["count"], 1);
    let events_path = cap_dir.join("studio-events.jsonl");
    let log = crate::screen_record_studio::read_studio_events(&events_path).unwrap();
    assert_eq!(log.events.len(), 1);
    assert_eq!(log.events[0].logical_ts, Some(1));
    assert_eq!(log.events[0].source, "camera");
    assert_eq!(log.events[0].kind, "transform");
    assert_eq!(log.events[0].x, Some(0.72));
}

#[cfg(unix)]
#[tokio::test]
async fn screen_record_studio_event_rejects_linked_capture_directory() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = temp.path().join("studio_link_guard.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "studio_link_guard", "dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let outside = temp.path().join("outside-capture");
    std::fs::create_dir(&outside).unwrap();
    let capture_id = "cap-studio-linked";
    let cache = crate::screen_record::screen_record_cache_dir(&project_dir).unwrap();
    symlink(&outside, cache.join(capture_id)).unwrap();

    let result = dispatch(
        &state,
        "screen_record.studio_event",
        json!({"capture_id": capture_id, "event": {
            "t_ms": 20, "source": "recording", "kind": "marker"
        }}),
        test_actor(),
    )
    .await;
    assert!(!result.ok, "linked capture directory must be refused");
    assert!(!outside.join("studio-events.jsonl").exists());
}

#[tokio::test]
async fn screen_record_studio_event_rejects_path_like_capture_id() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("studio_event_guard.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"studio_event_guard","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let r = dispatch(
        &state,
        "screen_record.studio_event",
        json!({
            "capture_id": "../escape",
            "event": {"t_ms": 0, "source": "camera", "kind": "visibility", "visible": true}
        }),
        test_actor(),
    )
    .await;

    assert!(!r.ok, "path-like capture ids must be rejected");
    assert_eq!(r.error.as_ref().unwrap().code, error_codes::INVALID_ARGS);
}

#[tokio::test]
async fn screen_record_studio_event_rejects_invalid_camera_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("studio_event_bounds.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"studio_event_bounds","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let capture_id = "cap-studio-bounds";
    let cap_dir = crate::screen_record::screen_record_cache_dir(&project_dir)
        .unwrap()
        .join(capture_id);
    std::fs::create_dir_all(&cap_dir).unwrap();

    let r = dispatch(
        &state,
        "screen_record.studio_event",
        json!({
            "capture_id": capture_id,
            "event": {
                "t_ms": 100,
                "source": "camera",
                "kind": "transform",
                "x": 1.5,
                "y": 0.5,
                "size": 0.20
            }
        }),
        test_actor(),
    )
    .await;

    assert!(!r.ok, "out-of-range Studio transform should fail");
    let err = r.error.as_ref().unwrap();
    assert_eq!(err.code, error_codes::INVALID_ARGS);
    assert!(
        err.message.contains("x"),
        "error should name the invalid field: {err:?}"
    );
}

#[test]
fn screen_record_project_file_resolver_rejects_outside_paths() {
    let dir = tempfile::tempdir().unwrap();
    let project_dir = dir.path().join("recorder_inputs.cutproj");
    let capture_dir = project_dir.join("cache/screen_record/cap-test");
    std::fs::create_dir_all(&capture_dir).unwrap();
    let inside = capture_dir.join("events.json");
    std::fs::write(&inside, "{}").unwrap();

    let resolved = resolve_existing_project_file(
        &project_dir,
        "cache/screen_record/cap-test/events.json",
        "EventTrack",
        "test resolver",
    )
    .unwrap();
    assert_eq!(resolved, inside.canonicalize().unwrap());

    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(&outside_dir).unwrap();
    let outside = outside_dir.join("events.json");
    std::fs::write(&outside, "{}").unwrap();

    let absolute_err = resolve_existing_project_file(
        &project_dir,
        outside.to_str().unwrap(),
        "EventTrack",
        "test resolver",
    )
    .expect_err("absolute outside EventTrack must be rejected");
    assert_eq!(absolute_err.code, error_codes::INVALID_ARGS);

    let relative_err = resolve_existing_project_file(
        &project_dir,
        "../outside/events.json",
        "EventTrack",
        "test resolver",
    )
    .expect_err("relative traversal EventTrack must be rejected");
    assert_eq!(relative_err.code, error_codes::INVALID_ARGS);
}

#[tokio::test]
async fn screen_record_stop_rejects_oversized_project_json() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("oversized.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"oversized","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let capture_id = "cap-oversized";
    let cap_dir = crate::screen_record::screen_record_cache_dir(&project_dir)
        .unwrap()
        .join(capture_id);
    std::fs::create_dir_all(&cap_dir).unwrap();
    let project_path = cap_dir.join("project.json");
    let source = cap_dir.join("source.mp4");
    std::fs::write(&source, b"not-real-video").unwrap();
    let oversized_note = "x".repeat((4 * 1024 * 1024) + 1);
    std::fs::write(
        &project_path,
        serde_json::to_vec(&json!({
            "source_video": source.display().to_string(),
            "events": {"note": oversized_note}
        }))
        .unwrap(),
    )
    .unwrap();

    let r = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": capture_id}),
        test_actor(),
    )
    .await;

    assert!(!r.ok, "oversized capture project should be rejected");
    assert_eq!(r.error.as_ref().unwrap().code, error_codes::INVALID_ARGS);
    assert!(
        r.error
            .as_ref()
            .unwrap()
            .message
            .contains("project.json is too large"),
        "unexpected error: {:?}",
        r.error
    );
}

#[tokio::test]
async fn screen_record_stop_requires_project_json_object() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("non_object.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"non_object","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let capture_id = "cap-non-object";
    let cap_dir = crate::screen_record::screen_record_cache_dir(&project_dir)
        .unwrap()
        .join(capture_id);
    std::fs::create_dir_all(&cap_dir).unwrap();
    std::fs::write(cap_dir.join("project.json"), b"[]").unwrap();

    let r = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": capture_id}),
        test_actor(),
    )
    .await;

    assert!(!r.ok, "non-object capture project should be rejected");
    assert_eq!(r.error.as_ref().unwrap().code, error_codes::INVALID_ARGS);
    assert!(
        r.error
            .as_ref()
            .unwrap()
            .message
            .contains("project.json must be an object"),
        "unexpected error: {:?}",
        r.error
    );
}

#[tokio::test]
async fn screen_record_stop_requires_source_video_for_all_modes() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("missing_source_field.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"missing_source_field","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let capture_id = "cap-missing-source-field";
    let cap_dir = crate::screen_record::screen_record_cache_dir(&project_dir)
        .unwrap()
        .join(capture_id);
    std::fs::create_dir_all(&cap_dir).unwrap();
    std::fs::write(
        cap_dir.join("project.json"),
        serde_json::to_vec(&json!({"events": {}})).unwrap(),
    )
    .unwrap();

    let r = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": capture_id, "autoedit": false}),
        test_actor(),
    )
    .await;

    assert!(
        !r.ok,
        "screen_record.stop should reject missing source_video"
    );
    let err = r.error.as_ref().unwrap();
    assert_eq!(err.code, error_codes::INVALID_ARGS);
    assert!(
        err.message.contains("source_video"),
        "error should name source_video: {err:?}"
    );
}

#[tokio::test]
async fn screen_record_stop_returns_webcam_studio_events_and_raw_streams() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("stop_studio_metadata.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"stop_studio_metadata","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let capture_id = "cap-stop-studio";
    let cap_dir = crate::screen_record::screen_record_cache_dir(&project_dir)
        .unwrap()
        .join(capture_id);
    std::fs::create_dir_all(&cap_dir).unwrap();
    let source = cap_dir.join("source.mp4");
    let webcam = cap_dir.join("webcam.mp4");
    let mic = cap_dir.join("mic.wav");
    let system = cap_dir.join("system.wav");
    std::fs::write(&source, b"screen").unwrap();
    std::fs::write(&webcam, b"camera").unwrap();
    std::fs::write(&mic, b"mic").unwrap();
    std::fs::write(&system, b"system").unwrap();
    let studio_events = cap_dir.join("studio-events.json");
    std::fs::write(
        &studio_events,
        serde_json::to_vec_pretty(&json!({
            "version": 1,
            "events": [
                {"t_ms": 0, "source": "camera", "kind": "visibility", "visible": true}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        cap_dir.join("project.json"),
        serde_json::to_vec(&json!({
            "source_video": source.display().to_string(),
            "webcam_video": webcam.display().to_string(),
            "audio": mic.display().to_string(),
            "input_hook": {"state":"unavailable", "backend":"rdevin_windows", "reason":"startup_failed", "capture_keys":true},
            "events": {
                "duration_ms": 1000, "screen_w": 320, "screen_h": 180,
                "cursor": [], "clicks": [], "scrolls": [], "keys": [],
                "cursor_correlation": {
                    "source": "wayland_pipewire_metadata", "state": "approximate",
                    "exact_clicks": 1, "approximate_clicks": 1,
                    "unavailable_clicks": 0, "max_metadata_age_ms": 100
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let r = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": capture_id, "autoedit": false}),
        test_actor(),
    )
    .await;

    assert!(r.ok, "{:?}", r.error);
    let result = r.result.as_ref().unwrap();
    assert_eq!(
        result["webcam"],
        webcam.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        result["studio_events"],
        studio_events.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        result["raw_streams"]["screen"],
        source.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        result["raw_streams"]["camera"],
        webcam.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        result["raw_streams"]["mic"],
        mic.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        result["raw_streams"]["system"],
        system.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        result["raw_streams"]["studio_events"],
        studio_events.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(
        result["cursor_correlation"]["state"], "approximate",
        "cursor-coordinate provenance must reach the stop receipt"
    );
    assert_eq!(result["cursor_correlation"]["max_metadata_age_ms"], 100);
    assert_eq!(result["input_hook"]["state"], "unavailable");
    assert_eq!(result["input_hook"]["reason"], "startup_failed");
    assert_eq!(result["input_hook"]["capture_keys"], true);
}

#[tokio::test]
async fn screen_record_autoedit_patches_webcam_timeline_from_studio_events() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("autoedit_studio.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"autoedit_studio","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let cap_dir = crate::screen_record::screen_record_cache_dir(&project_dir)
        .unwrap()
        .join("cap-autoedit-studio");
    std::fs::create_dir_all(&cap_dir).unwrap();
    let events = cap_dir.join("events.json");
    let webcam = cap_dir.join("webcam.mp4");
    let studio_events = cap_dir.join("studio-events.json");
    std::fs::write(
        &events,
        serde_json::to_vec_pretty(&json!({
            "duration_ms": 3000,
            "screen_w": 320,
            "screen_h": 180,
            "monitors": [],
            "cursor": [],
            "clicks": [],
            "scrolls": [],
            "keys": []
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(&webcam, b"camera").unwrap();
    std::fs::write(
        &studio_events,
        serde_json::to_vec_pretty(&json!({
            "version": 1,
            "events": [
                {"t_ms": 500, "source": "camera", "kind": "transform", "x": 0.10, "y": 0.20, "size": 0.30, "shape": "circle"},
                {"t_ms": 1500, "source": "camera", "kind": "visibility", "visible": false}
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let r = dispatch(
        &state,
        "screen_record.autoedit",
        json!({
            "track": events.display().to_string(),
            "webcam": webcam.display().to_string(),
            "camera_artifact": {
                "schema": "shellx-record/camera-artifact/1",
                "capture_id": "cap_autoedit_studio",
                "artifact_id": "camera_autoedit",
                "video": "camera/camera.mp4",
                "clock": {"first_frame_offset_ms": 500, "end_frame_offset_ms": 1500},
                "media": {
                    "width": 320, "height": 180, "fps_num": 30, "fps_den": 1,
                    "frame_count": 30, "duration_ms": 1000, "sha256": "a".repeat(64),
                },
                "terminal_state": "complete",
            },
            "studio_events": studio_events.display().to_string()
        }),
        test_actor(),
    )
    .await;

    assert!(r.ok, "{:?}", r.error);
    let plan_path = r.result.as_ref().unwrap()["plan"].as_str().unwrap();
    let plan: serde_json::Value =
        serde_json::from_slice(&std::fs::read(plan_path).unwrap()).unwrap();
    assert_eq!(
        plan["webcam"]["source"],
        webcam.canonicalize().unwrap().display().to_string()
    );
    assert_eq!(plan["webcam"]["timeline"][0]["t_ms"], 500);
    assert_eq!(plan["webcam"]["timeline"][0]["x"], 0.10);
    assert_eq!(plan["webcam"]["timeline"][1]["visible"], false);
    assert_eq!(plan["webcam"]["camera_clock"]["first_frame_offset_ms"], 500);
    assert_eq!(plan["webcam"]["camera_clock"]["end_frame_offset_ms"], 1500);
}

#[tokio::test]
async fn screen_record_stop_mux_raw_requires_existing_source_video() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("mux_missing_source.cutproj");
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"mux_missing_source","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let capture_id = "cap-missing-source";
    let cap_dir = crate::screen_record::screen_record_cache_dir(&project_dir)
        .unwrap()
        .join(capture_id);
    std::fs::create_dir_all(&cap_dir).unwrap();
    let missing = cap_dir.join("missing-source.mp4");
    std::fs::write(
        cap_dir.join("project.json"),
        serde_json::to_vec(&json!({
            "source_video": missing.display().to_string(),
            "events": {}
        }))
        .unwrap(),
    )
    .unwrap();

    let r = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": capture_id, "autoedit": false, "mux_raw": true}),
        test_actor(),
    )
    .await;

    assert!(
        !r.ok,
        "mux_raw should not silently succeed without a source video"
    );
    let err = r.error.as_ref().unwrap();
    assert_eq!(err.code, error_codes::NOT_FOUND);
    assert!(
        err.message.contains("source_video"),
        "error should name the missing source_video: {err:?}"
    );
}

/// End-to-end placement: a recording WITH a sibling `system.wav` is polished
/// -> the desktop/system audio lands on its OWN `a_system` audio track (the video's
/// muxed mic already splits to its own track via linked-A/V import). The synthetic
/// capture lives under the project cache, matching the containment contract used
/// by `screen_record.stop` output.
#[tokio::test]
async fn f16_polish_places_system_audio() {
    let dir = tempfile::tempdir().unwrap();
    let project_dir = dir.path().join("f16.cutproj");
    let state = AppState::new();
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"f16","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);
    let cap = project_dir
        .join("cache")
        .join("screen_record")
        .join("fixture");
    std::fs::create_dir_all(&cap).unwrap();
    let source = cap.join("rec.mp4");
    let ff1 = std::process::Command::new("ffmpeg")
        .args([
            "-nostats",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=640x360:rate=30:duration=3",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-t",
            "3",
            "-pix_fmt",
            "yuv420p",
            "-shortest",
            "-y",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(ff1.success(), "synthetic recording mux failed");
    let syswav = cap.join("system.wav");
    let ff2 = std::process::Command::new("ffmpeg")
        .args([
            "-nostats",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=5",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-y",
        ])
        .arg(&syswav)
        .status()
        .unwrap();
    assert!(ff2.success(), "system.wav synth failed");
    std::fs::write(
        cap.join("system-audio.json"),
        br#"{"schema":"shellx-cut/system-audio-timing/1","first_packet_offset_ms":2100}"#,
    )
    .unwrap();

    let plan = record_core::EditPlan::empty(640, 360, 3000, 30.0);
    let plan_path = cap.join("plan.json");
    std::fs::write(&plan_path, serde_json::to_vec_pretty(&plan).unwrap()).unwrap();

    let pr = dispatch(
        &state,
        "screen_record.polish",
        json!({"source": source.display().to_string(), "plan": plan_path.display().to_string()}),
        test_actor(),
    )
    .await;
    assert!(pr.ok, "polish failed: {:?}", pr.error);
    assert!(
        pr.result
            .as_ref()
            .and_then(|r| r["system_clip_id"].as_str())
            .is_some(),
        "no system_clip_id in polish result: {:?}",
        pr.result
    );
    let guard = state.project.read().await;
    let proj = &guard.as_ref().unwrap().project;
    let sys_track = proj.tracks.iter().find(|t| t.id == "a_system");
    assert!(
        sys_track.is_some(),
        "no a_system track; tracks: {:?}",
        proj.tracks.iter().map(|t| &t.id).collect::<Vec<_>>()
    );
    let sys_media = sys_track.unwrap().clips.iter().find_map(|c| match c {
        cut_core::Clip::Media(m) => Some(m),
        _ => None,
    });
    assert!(sys_media.is_some(), "a_system track has no media clip");
    let m = sys_media.unwrap();
    let sys_dur = m.src_out_ms.saturating_sub(m.src_in_ms);
    let system_at_ms = sys_track
        .unwrap()
        .clips
        .iter()
        .take_while(|clip| !matches!(clip, cut_core::Clip::Media(media) if media.id == m.id))
        .map(cut_core::Clip::timeline_duration_ms)
        .sum::<u64>();
    assert_eq!(
        system_at_ms, 2_100,
        "system audio must preserve its first-packet offset"
    );
    assert!(
        (850..=950).contains(&sys_dur),
        "a_system clip must end with the video after the 2100ms packet offset, got {sys_dur}ms"
    );
}

#[test]
fn screen_record_polish_subverb_failure_names_system_audio_step() {
    let inner = CutError::new(
        error_codes::INVALID_ARGS,
        "track kind mismatch",
        "audio cannot be inserted on a video track",
    );
    let res = VerbResult::err(inner);
    let err = screen_record_polish_subverb_error("system audio insert", &res)
        .expect("failed sub-verb should become a polish error");
    assert_eq!(err.code, error_codes::INVALID_ARGS);
    assert!(err.message.contains("system audio insert failed"));
    assert!(err.cause.contains("audio cannot be inserted"));

    let res = VerbResult::err(CutError::new(
        error_codes::INVALID_ARGS,
        "track kind mismatch",
        "audio cannot be inserted on a video track at /private/polish-input.wav",
    ));
    let err = screen_record_polish_subverb_error("system audio insert", &res).unwrap();
    assert!(!serde_json::to_string(&err).unwrap().contains("/private/"));

    let mut empty = VerbResult::err(CutError::new(error_codes::JOB_FAILED, "unused", "unused"));
    empty.error = None;
    let none_err = screen_record_polish_subverb_error("timeline insert", &empty).unwrap();
    assert_eq!(
        none_err.message,
        "Cut could not add this recording to the timeline."
    );
    assert_eq!(
        none_err.cause,
        "Cut received no error details while adding the recording."
    );
    assert_ne!(none_err.cause, none_err.message);
}

#[tokio::test]
async fn stop_with_damaged_project_json_reports_distinct_cause_and_recovery_step() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = dir.path().join("damaged_stop.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "damaged_stop", "dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let capture_dir = crate::screen_record::screen_record_cache_dir(&project_dir)
        .unwrap()
        .join("cap_damaged");
    std::fs::create_dir_all(&capture_dir).unwrap();
    std::fs::write(capture_dir.join("project.json"), b"{not valid json").unwrap();

    let stopped = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": "cap_damaged"}),
        test_actor(),
    )
    .await;
    assert!(!stopped.ok);
    let err = stopped.error.unwrap();
    assert_eq!(err.code, error_codes::INVALID_ARGS);
    assert_eq!(err.message, "The saved recording information is damaged.");
    assert_eq!(err.cause, "Cut could not read its format.");
    assert_ne!(err.cause, err.message);
    assert!(
        err.suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("restore")),
        "{err:?}"
    );
}

#[test]
fn stop_timeout_open_read_and_events_save_errors_keep_distinct_causes() {
    let timeout = stop_timeout_error();
    assert_eq!(
        timeout.message,
        "The recording did not finish saving in time."
    );
    assert_ne!(timeout.cause, timeout.message);
    assert!(
        timeout
            .suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("screen_record.pending") && !a.contains("PersistMode")),
        "{timeout:?}"
    );

    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("private-stop-dir/project.json");
    let open_err = open_recording_project(&missing).unwrap_err();
    assert_eq!(
        open_err.message,
        "Cut could not open the saved recording information."
    );
    assert!(
        open_err.cause.contains("could not be found"),
        "{open_err:?}"
    );
    assert!(!serde_json::to_string(&open_err)
        .unwrap()
        .contains("private-stop-dir"));

    let dir_as_file = dir.path().join("project_dir");
    std::fs::create_dir(&dir_as_file).unwrap();
    if let Ok(file) = std::fs::File::open(&dir_as_file) {
        let read_err = read_recording_project(file, 1024).unwrap_err();
        assert_eq!(
            read_err.message,
            "Cut opened the recording information but could not read it completely."
        );
        assert_ne!(read_err.cause, read_err.message);
    }

    let events_err = write_events_file(&missing, b"{}").unwrap_err();
    assert_eq!(
        events_err.message,
        "The recording events could not be saved."
    );
    assert_ne!(events_err.cause, events_err.message);
    assert!(!serde_json::to_string(&events_err)
        .unwrap()
        .contains("private-stop-dir"));
}

#[tokio::test]
async fn screen_record_polish_and_twice_updated_video_keeps_earlier_renders_until_settings_removes_them(
) {
    let dir = tempfile::tempdir().unwrap();
    let project_dir = dir.path().join("take_renders.cutproj");
    let state = AppState::new();
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"take_renders","dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);
    let canonical_dir = state.project.read().await.as_ref().unwrap().dir.clone();
    let cap = canonical_dir.join("cache/screen_record/cap-1");
    std::fs::create_dir_all(&cap).unwrap();
    let source = cap.join("source.mp4");
    let ff = std::process::Command::new("ffmpeg")
        .args([
            "-nostats",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x180:rate=30:duration=4",
            "-pix_fmt",
            "yuv420p",
            "-y",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(ff.success(), "synthetic source.mp4 failed");
    std::fs::write(cap.join("events.json"), b"{}").unwrap();
    let mut plan = record_core::EditPlan::empty(320, 180, 4000, 30.0);
    plan.cursor.smoothed = vec![
        record_core::CursorSample {
            t_ms: 0,
            x: 80.0,
            y: 45.0,
        },
        record_core::CursorSample {
            t_ms: 1500,
            x: 240.0,
            y: 135.0,
        },
    ];
    let plan_path = cap.join("plan.json");
    std::fs::write(&plan_path, serde_json::to_vec_pretty(&plan).unwrap()).unwrap();

    let pr = dispatch(
        &state,
        "screen_record.polish",
        json!({"source": source.display().to_string(), "plan": plan_path.display().to_string()}),
        test_actor(),
    )
    .await;
    assert!(pr.ok, "polish failed: {:?}", pr.error);
    let polish_res = pr.result.unwrap();
    let clip_id = polish_res["clip_id"].as_str().unwrap().to_string();
    let initial_baked = std::path::PathBuf::from(polish_res["baked"].as_str().unwrap());
    let render_folder = initial_baked.parent().unwrap().to_path_buf();
    assert!(
        render_folder
            .parent()
            .is_some_and(|p| p.ends_with("cache/screen_record/renders")),
        "initial polish must land inside the take's own renders folder, got {}",
        initial_baked.display()
    );

    let add = dispatch(
        &state,
        "screen_record.zoom_add",
        json!({"clip": clip_id, "at_ms": 500, "duration_ms": 1000, "scale": 2.0}),
        test_actor(),
    )
    .await;
    assert!(add.ok, "{:?}", add.error);
    let zoom_id = add.result.unwrap()["segment"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut current_baked = initial_baked.clone();
    for scale in [2.5f64, 3.0f64] {
        let up = dispatch(
            &state,
            "screen_record.zoom_update",
            json!({"clip": clip_id, "id": zoom_id, "scale": scale}),
            test_actor(),
        )
        .await;
        assert!(up.ok, "{:?}", up.error);
        let rf = dispatch(
            &state,
            "screen_record.take_refresh",
            json!({"clip": clip_id}),
            test_actor(),
        )
        .await;
        assert!(rf.ok, "{:?}", rf.error);
        let jid = rf.result.unwrap()["job_id"].as_str().unwrap().to_string();
        let mut done = None;
        for _ in 0..6_000 {
            let job = state.jobs.get(&jid).unwrap();
            if matches!(
                job.state,
                crate::jobs::JobState::Done | crate::jobs::JobState::Failed
            ) {
                done = Some(job);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let job = done.expect("take_refresh finishes");
        assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);
        let result = job.result.as_ref().unwrap();
        assert_eq!(result["earlier_render"]["status"], "kept", "{result}");
        assert!(
            result["earlier_render"]["message"]
                .as_str()
                .unwrap()
                .contains("Settings"),
            "{result}"
        );
        assert!(
            current_baked.exists(),
            "previous render {} must stay for Undo",
            current_baked.display()
        );
        current_baked = std::path::PathBuf::from(result["baked"].as_str().unwrap());
    }

    let mp4s_left = || {
        std::fs::read_dir(&render_folder)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("mp4"))
            .count()
    };
    assert_eq!(mp4s_left(), 3, "{}", render_folder.display());
    assert!(initial_baked.exists());

    let top_mp4s: Vec<_> = std::fs::read_dir(canonical_dir.join("cache/screen_record"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("mp4"))
        .collect();
    assert!(
        top_mp4s.is_empty(),
        "cache/screen_record should have no top-level renders: {top_mp4s:?}"
    );

    let preview = dispatch(
        &state,
        "screen_record.render_cache_preview",
        json!({}),
        test_actor(),
    )
    .await;
    assert!(preview.ok, "{:?}", preview.error);
    let pval = preview.result.unwrap();
    assert_eq!(pval["files"].as_array().unwrap().len(), 2, "{pval}");
    assert_eq!(pval["removable_files"], 2, "{pval}");
    assert!(pval["files"][0]["bytes"].as_u64().unwrap() > 0, "{pval}");
    assert_eq!(
        pval["legacy"]["files"].as_array().unwrap().len(),
        0,
        "{pval}"
    );
    let removed = dispatch(
        &state,
        "screen_record.render_cache_remove",
        json!({"plan_id": pval["plan_id"], "confirm": true}),
        test_actor(),
    )
    .await;
    assert!(removed.ok, "{:?}", removed.error);
    assert_eq!(mp4s_left(), 1, "{}", render_folder.display());
    assert!(!initial_baked.exists());
    assert!(current_baked.exists());
}

include!("screen_record_camera.rs");

#[path = "screen_record_region_start.rs"]
mod region_start;
