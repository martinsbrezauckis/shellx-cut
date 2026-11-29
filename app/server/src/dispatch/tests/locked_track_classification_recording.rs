//! Recording commands that reach their live locked-track checks with valid takes.
use super::*;

async fn recording_with_camera() -> (tempfile::TempDir, AppState) {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let dir = root.path().join("recording.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"recording","dir":dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let cache = dir.join("cache/screen_record/classification");
    std::fs::create_dir_all(&cache).unwrap();
    let plan = cache.join("plan.json");
    let edit_plan = record_core::EditPlan::empty(640, 360, 1000, 30.0);
    std::fs::write(&plan, serde_json::to_vec(&edit_plan).unwrap()).unwrap();
    let events = cache.join("events.json");
    let event_track = record_core::EventTrack {
        duration_ms: 1000,
        screen_w: 640,
        screen_h: 360,
        monitors: vec![],
        cursor: vec![],
        clicks: vec![],
        scrolls: vec![],
        keys: vec![],
        cursor_correlation: record_core::CursorCorrelation::default(),
    };
    std::fs::write(&events, serde_json::to_vec(&event_track).unwrap()).unwrap();

    {
        let mut guard = state.project.write().await;
        let project = &mut guard.as_mut().unwrap().project;
        project.assets.insert(
            "a1".into(),
            serde_json::from_value(json!({"path":"screen.mp4","hash":"sha256:screen"})).unwrap(),
        );
        project.assets.insert(
            "a2".into(),
            serde_json::from_value(
                json!({"path":cache.join("camera.mp4"),"hash":format!("sha256:{}", "a".repeat(64))}),
            )
            .unwrap(),
        );
        let mut camera_track = project.tracks[0].clone();
        camera_track.id = "v2".into();
        camera_track.clips.clear();
        project.tracks.push(camera_track);
        project.tracks[0].clips.push(
            serde_json::from_value(json!({"id":"c1","asset":"a1","src_in_ms":0,"src_out_ms":1000}))
                .unwrap(),
        );
        project.track_mut("v2").unwrap().clips.push(
            serde_json::from_value(json!({"id":"c2","asset":"a2","src_in_ms":0,"src_out_ms":1000}))
                .unwrap(),
        );
        project.recordings.push(serde_json::from_value(json!({
            "id":"take1","capture_folder":cache,"source":"screen.mp4","events":events,
            "pending_plan":plan,"applied_plan":plan,"clip_ids":["c1"],"asset":"a1","segments":[],
            "camera_asset":"a2","camera_clip":"c2",
            "camera_artifact":{"schema":"shellx-record/camera-artifact/1","capture_id":"capture","artifact_id":"camera","video":"camera.mp4","media":{"sha256":"a".repeat(64),"duration_ms":1000}},
            "camera_look":{"transform":{"x":0.1,"y":0.2,"scale":0.25,"opacity":1.0,"shape":"circle"},"keyframes":[]}
        })).unwrap());
    }
    (root, state)
}

#[tokio::test]
async fn recording_edits_refuse_the_actual_locked_target() {
    recording_edits_refuse_the_actual_locked_target_case().await;
}

pub(super) async fn recording_edits_refuse_the_actual_locked_target_case() {
    for (verb, args, target, seed_zoom) in [
        (
            "screen_record.camera_reset",
            json!({"clip":"c2"}),
            "v2",
            false,
        ),
        (
            "screen_record.zoom_set",
            json!({"clip":"c1","segments":[]}),
            "v1",
            false,
        ),
        (
            "screen_record.zoom_add",
            json!({"clip":"c1","at_ms":100,"duration_ms":500}),
            "v1",
            false,
        ),
        (
            "screen_record.zoom_update",
            json!({"clip":"c1","id":"z1","scale":3.0}),
            "v1",
            true,
        ),
        (
            "screen_record.zoom_remove",
            json!({"clip":"c1","id":"z1"}),
            "v1",
            true,
        ),
        ("screen_record.zoom_auto", json!({"clip":"c1"}), "v1", false),
    ] {
        let (_unlocked_root, unlocked) = recording_with_camera().await;
        if seed_zoom {
            let seed = dispatch(
                &unlocked,
                "screen_record.zoom_add",
                json!({"clip":"c1","at_ms":100,"duration_ms":500}),
                test_actor(),
            )
            .await;
            assert!(
                seed.ok,
                "{verb} fixture could not add a zoom: {:?}",
                seed.error
            );
        }
        let successful = dispatch(&unlocked, verb, args.clone(), test_actor()).await;
        assert!(
            successful.ok,
            "{verb} did not reach a valid edit: {:?}",
            successful.error
        );

        let (_locked_root, locked) = recording_with_camera().await;
        if seed_zoom {
            let seed = dispatch(
                &locked,
                "screen_record.zoom_add",
                json!({"clip":"c1","at_ms":100,"duration_ms":500}),
                test_actor(),
            )
            .await;
            assert!(
                seed.ok,
                "{verb} locked fixture could not add a zoom: {:?}",
                seed.error
            );
        }
        {
            let mut guard = locked.project.write().await;
            guard
                .as_mut()
                .unwrap()
                .project
                .track_mut(target)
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
            .clone();
        let refused = dispatch(&locked, verb, args, test_actor()).await;
        let error = refused
            .error
            .unwrap_or_else(|| panic!("{verb} changed a locked track"));
        assert_eq!(
            error.code,
            cut_core::error_codes::CONFLICT,
            "{verb}: {error:?}"
        );
        assert!(error.cause.contains(target), "{verb}: {error:?}");
        assert!(
            error
                .suggested_action
                .as_deref()
                .unwrap_or("")
                .contains("edit.track_lock"),
            "{verb}: {error:?}"
        );
        assert_eq!(
            locked.project.read().await.as_ref().unwrap().project,
            before,
            "{verb}"
        );
    }
}
