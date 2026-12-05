//! Real capture files exercise the placement lock after capture preparation.
use super::*;

async fn project_for_capture() -> (tempfile::TempDir, AppState, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let dir = root.path().join("capture.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"capture","dir":dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    (root, state, dir)
}

fn picture(path: &std::path::Path) {
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-nostats",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:size=320x180:rate=30:duration=1",
            "-pix_fmt",
            "yuv420p",
            "-y",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "could not make the fixture video");
}

async fn set_v1_locked(state: &AppState) {
    let mut guard = state.project.write().await;
    guard
        .as_mut()
        .unwrap()
        .project
        .track_mut("v1")
        .unwrap()
        .locked = true;
}

#[tokio::test]
async fn polish_places_only_on_an_unlocked_track() {
    polish_places_only_on_an_unlocked_track_case().await;
}

pub(super) async fn polish_places_only_on_an_unlocked_track_case() {
    for locked in [false, true] {
        let (_root, state, dir) = project_for_capture().await;
        let capture = crate::screen_record::screen_record_cache_dir(&dir)
            .unwrap()
            .join("classification_polish");
        std::fs::create_dir_all(&capture).unwrap();
        let source = capture.join("source.mp4");
        picture(&source);
        let plan = capture.join("plan.json");
        std::fs::write(
            &plan,
            serde_json::to_vec(&record_core::EditPlan::empty(320, 180, 1000, 30.0)).unwrap(),
        )
        .unwrap();
        if locked {
            set_v1_locked(&state).await;
        }
        let before = state
            .project
            .read()
            .await
            .as_ref()
            .unwrap()
            .project
            .tracks
            .clone();
        let reply = dispatch(
            &state,
            "screen_record.polish",
            json!({"source":source,"plan":plan,"track":"v1"}),
            test_actor(),
        )
        .await;
        if locked {
            let error = reply
                .error
                .expect("polish must refuse the locked destination");
            assert_eq!(error.code, cut_core::error_codes::CONFLICT, "{error:?}");
            assert!(error.cause.contains("v1"), "{error:?}");
            assert!(
                error
                    .suggested_action
                    .as_deref()
                    .unwrap_or("")
                    .contains("edit.track_lock"),
                "{error:?}"
            );
            assert_eq!(
                state.project.read().await.as_ref().unwrap().project.tracks,
                before
            );
        } else {
            assert!(
                reply.ok,
                "unlocked polish fixture failed: {:?}",
                reply.error
            );
            assert!(
                state
                    .project
                    .read()
                    .await
                    .as_ref()
                    .unwrap()
                    .project
                    .track("v1")
                    .unwrap()
                    .clips
                    .len()
                    > before[0].clips.len()
            );
        }
    }
}

#[tokio::test]
async fn recover_places_only_on_an_unlocked_track() {
    recover_places_only_on_an_unlocked_track_case().await;
}

pub(super) async fn recover_places_only_on_an_unlocked_track_case() {
    for locked in [false, true] {
        let (_root, state, dir) = project_for_capture().await;
        let capture_id = "classification_recover";
        let capture = crate::screen_record::create_capture_dir(&dir, capture_id).unwrap();
        let capture = crate::screen_record::strip_verbatim_prefix(&capture);
        record_recovery::ManifestOwner::begin(
            &capture,
            record_recovery::CaptureStart::new(capture_id, 15_000),
        )
        .unwrap();
        picture(&capture.join("source.mp4"));
        record_recovery::ManifestOwner::open(&capture)
            .unwrap()
            .publish_receipt(record_recovery::RecoveryReceipt {
                state: record_recovery::RecoveryState::Complete,
                recovered_segments: 0,
                lost_tail_ms: Some(0),
                lost_tail_lower_bound_ms: 0,
                lost_tail_upper_bound_ms: Some(0),
                audio_first_packet_offset_ms: None,
                source: Some("source.mp4".into()),
                note: "test".into(),
            })
            .unwrap();
        if locked {
            set_v1_locked(&state).await;
        }
        let before = state
            .project
            .read()
            .await
            .as_ref()
            .unwrap()
            .project
            .tracks
            .clone();
        let reply = dispatch(
            &state,
            "screen_record.recover",
            json!({"capture_id":capture_id}),
            test_actor(),
        )
        .await;
        if locked {
            let error = reply
                .error
                .expect("recover must refuse the locked destination");
            assert_eq!(error.code, cut_core::error_codes::CONFLICT, "{error:?}");
            assert!(error.cause.contains("v1"), "{error:?}");
            assert!(
                error
                    .suggested_action
                    .as_deref()
                    .unwrap_or("")
                    .contains("edit.track_lock"),
                "{error:?}"
            );
            assert_eq!(
                state.project.read().await.as_ref().unwrap().project.tracks,
                before
            );
        } else {
            assert!(
                reply.ok,
                "unlocked recover fixture failed: {:?}",
                reply.error
            );
            assert!(
                state
                    .project
                    .read()
                    .await
                    .as_ref()
                    .unwrap()
                    .project
                    .track("v1")
                    .unwrap()
                    .clips
                    .len()
                    > before[0].clips.len()
            );
        }
    }
}

async fn editable_take_for_refresh() -> (tempfile::TempDir, AppState) {
    let (root, state, dir) = project_for_capture().await;
    let capture = crate::screen_record::screen_record_cache_dir(&dir)
        .unwrap()
        .join("classification_refresh");
    std::fs::create_dir_all(&capture).unwrap();
    let source = capture.join("source.mp4");
    picture(&source);
    let plan = capture.join("plan.json");
    std::fs::write(
        &plan,
        serde_json::to_vec(&record_core::EditPlan::empty(320, 180, 1000, 30.0)).unwrap(),
    )
    .unwrap();
    let events = capture.join("events.json");
    std::fs::write(&events, b"{}").unwrap();
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        let source_hash = cut_core::hash_file(&source).unwrap();
        let asset: cut_core::Asset = serde_json::from_value(json!({
            "path": source,
            "hash": source_hash,
            "probe": {"duration_ms":1000,"width":320,"height":180}
        }))
        .unwrap();
        store
            .apply_atomic_media_insert_plan(
                &"d".repeat(64),
                vec![asset],
                vec![json!({"track":"v1","at_ms":0,"src_range_ms":[0,1000]})],
                test_actor(),
                None,
            )
            .unwrap();
        store
            .apply(
                "screen_record.take_link",
                json!({"recording":{
                    "id":"take1","capture_folder":capture,"source":source,"events":events,
                    "pending_plan":plan,"applied_plan":plan,"clip_ids":["c1"],
                    "asset":"a1","segments":[]
                }}),
                test_actor(),
                None,
            )
            .unwrap();
    }
    (root, state)
}

async fn refresh_terminal(state: &AppState) -> serde_json::Value {
    let started = dispatch(
        state,
        "screen_record.take_refresh",
        json!({"clip":"c1"}),
        test_actor(),
    )
    .await;
    assert!(
        started.ok,
        "valid refresh was not admitted: {:?}",
        started.error
    );
    let job_id = started.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    tokio::time::timeout(std::time::Duration::from_secs(120), async {
        loop {
            let reply =
                dispatch(state, "jobs.status", json!({"job_id":job_id}), test_actor()).await;
            assert!(reply.ok, "jobs.status failed: {:?}", reply.error);
            let job = reply.result.unwrap();
            if job["state"] == "done" || job["state"] == "failed" {
                break job;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("refresh job did not finish")
}

#[tokio::test]
async fn refresh_refuses_a_locked_recording_clip_after_a_valid_bake() {
    refresh_refuses_a_locked_recording_clip_after_a_valid_bake_case().await;
}

pub(super) async fn refresh_refuses_a_locked_recording_clip_after_a_valid_bake_case() {
    let (_unlocked_root, unlocked) = editable_take_for_refresh().await;
    let good = refresh_terminal(&unlocked).await;
    assert_eq!(good["state"], "done", "unlocked refresh failed: {good}");

    let (_locked_root, locked) = editable_take_for_refresh().await;
    set_v1_locked(&locked).await;
    let before = locked
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .project
        .tracks
        .clone();
    let blocked = refresh_terminal(&locked).await;
    assert_eq!(
        blocked["state"], "failed",
        "locked refresh succeeded: {blocked}"
    );
    assert_eq!(
        blocked["error"]["code"],
        cut_core::error_codes::CONFLICT,
        "{blocked}"
    );
    assert!(
        blocked["error"]["cause"]
            .as_str()
            .unwrap_or("")
            .contains("v1"),
        "{blocked}"
    );
    assert!(
        blocked["error"]["suggested_action"]
            .as_str()
            .unwrap_or("")
            .contains("edit.track_lock"),
        "{blocked}"
    );
    assert_eq!(
        locked.project.read().await.as_ref().unwrap().project.tracks,
        before
    );
}

async fn legacy_camera_project() -> (tempfile::TempDir, AppState, String) {
    use sha2::{Digest, Sha256};
    let (root, state, dir) = project_for_capture().await;
    let cache = dir.join("cache/screen_record");
    let capture = cache.join("cap_1000_0");
    std::fs::create_dir_all(capture.join("camera")).unwrap();
    let source = capture.join("source.mp4");
    std::fs::write(&source, b"synthetic-06118-source-mp4").unwrap();
    let source_hash = cut_core::hash_file(&source).unwrap();
    let duration_ms = 5000;
    let events = record_core::EventTrack {
        duration_ms,
        screen_w: 1920,
        screen_h: 1080,
        monitors: vec![],
        cursor: vec![],
        clicks: vec![],
        scrolls: vec![],
        keys: vec![],
        cursor_correlation: record_core::CursorCorrelation::default(),
    };
    std::fs::write(
        capture.join("events.json"),
        serde_json::to_vec(&events).unwrap(),
    )
    .unwrap();
    let camera = capture.join("camera/camera_01.mp4");
    let camera_bytes = b"synthetic-06118-cam-mp4";
    std::fs::write(&camera, camera_bytes).unwrap();
    let camera_hash = format!("{:x}", Sha256::digest(camera_bytes));
    let artifact = record_core::CameraArtifact::new(
        "cap_1000_0",
        "camera_01",
        "camera/camera_01.mp4",
        record_core::CameraClockRange {
            first_frame_offset_ms: 0,
            end_frame_offset_ms: duration_ms,
        },
        record_core::CameraMediaFacts {
            width: 640,
            height: 480,
            fps_num: 30,
            fps_den: 1,
            frame_count: 150,
            duration_ms,
            sha256: camera_hash.clone(),
        },
        record_core::CameraTerminalState::Complete,
    )
    .unwrap();
    std::fs::write(
        capture.join("project.json"),
        serde_json::to_vec(&json!({
            "schema":"shellx-record/1",
            "source_video":"source.mp4",
            "settings":{},
            "events":events,
            "camera_artifact":artifact,
        }))
        .unwrap(),
    )
    .unwrap();
    let mut digest = Sha256::new();
    digest.update(artifact.schema.as_bytes());
    digest.update([0]);
    digest.update(artifact.capture_id.as_bytes());
    digest.update([0]);
    digest.update(artifact.artifact_id.as_bytes());
    let camera_track = format!("v_camera_{}", &format!("{:x}", digest.finalize())[..32]);

    let mut plan = record_core::EditPlan::empty(1920, 1080, duration_ms, 30.0);
    plan.webcam = Some(
        serde_json::from_value(json!({
            "source":camera,"shape":{"shape":"circle"},"anchor":"bottom_right",
            "margin":0.05,"size":0.3,"timeline":[]
        }))
        .unwrap(),
    );
    let plan_bytes = serde_json::to_vec_pretty(&plan).unwrap();
    let plan_hash = format!("{:x}", Sha256::digest(&plan_bytes));
    std::fs::write(cache.join(format!("plan-{plan_hash}.json")), &plan_bytes).unwrap();
    let baked = cache.join(format!(
        "{}_{}_v.mp4",
        source_hash.replace(':', "_"),
        &plan_hash[..16]
    ));
    std::fs::write(&baked, b"synthetic-baked-06118-mp4").unwrap();
    let baked_hash = cut_core::hash_file(&baked).unwrap();
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .apply_atomic_media_insert_plan(
                &"1".repeat(64),
                vec![cut_core::Asset {
            full_file_digest: None,
                    path: baked.to_string_lossy().into_owned(),
                    hash: baked_hash,
                    probe: Some(json!({"kind":"video","duration_ms":duration_ms,"width":1920,"height":1080})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                }],
                vec![json!({"track":"v1","at_ms":0,"src_range_ms":[0,duration_ms]})],
                test_actor(),
                None,
            )
            .unwrap();
        store
            .apply(
                "edit.add_track",
                json!({"kind":"video","id":camera_track}),
                test_actor(),
                None,
            )
            .unwrap();
        store
            .apply(
                "edit.track_visible",
                json!({"track":camera_track,"on":false}),
                test_actor(),
                None,
            )
            .unwrap();
        store
            .apply_atomic_media_insert_plan(
                &"2".repeat(64),
                vec![cut_core::Asset {
                    full_file_digest: None,
                    path: camera.to_string_lossy().into_owned(),
                    hash: cut_core::hash_file(&camera).unwrap(),
                    probe: Some(
                        json!({"kind":"video","duration_ms":duration_ms,"width":640,"height":480}),
                    ),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                }],
                vec![json!({"track":camera_track,"at_ms":0,"src_range_ms":[0,duration_ms]})],
                test_actor(),
                None,
            )
            .unwrap();
    }
    (root, state, camera_track)
}

#[tokio::test]
async fn make_editable_refuses_its_locked_camera_clip() {
    make_editable_refuses_its_locked_camera_clip_case().await;
}

pub(super) async fn make_editable_refuses_its_locked_camera_clip_case() {
    let (_unlocked_root, unlocked, _) = legacy_camera_project().await;
    let good = dispatch(
        &unlocked,
        "screen_record.make_editable",
        json!({"clip":"c1"}),
        test_actor(),
    )
    .await;
    assert!(good.ok, "valid legacy conversion failed: {:?}", good.error);

    let (_locked_root, locked, camera_track) = legacy_camera_project().await;
    {
        let mut guard = locked.project.write().await;
        guard
            .as_mut()
            .unwrap()
            .project
            .track_mut(&camera_track)
            .unwrap()
            .locked = true;
    }
    let before = locked
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .project
        .tracks
        .clone();
    let reply = dispatch(
        &locked,
        "screen_record.make_editable",
        json!({"clip":"c1"}),
        test_actor(),
    )
    .await;
    let error = reply
        .error
        .expect("conversion must refuse the locked camera clip");
    assert_eq!(error.code, cut_core::error_codes::CONFLICT, "{error:?}");
    assert!(error.cause.contains(&camera_track), "{error:?}");
    assert!(
        error
            .suggested_action
            .as_deref()
            .unwrap_or("")
            .contains("edit.track_lock"),
        "{error:?}"
    );
    assert_eq!(
        locked.project.read().await.as_ref().unwrap().project.tracks,
        before
    );
}
