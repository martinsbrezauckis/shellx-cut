//! A user-owned program track survives automatic multicamera edits.

use super::*;

#[tokio::test]
async fn multicam_switch_does_not_destroy_user_program_track() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"mc","dir": dir.path().join("mc.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    // This is a metadata-only multicam test. Do not launch an import job on
    // fake bytes: its legitimate unreadable-file cleanup races these edits.
    for name in ["cam1.mp4", "cam2.mp4"] {
        let asset = cut_core::Asset {
            full_file_digest: None,
            path: dir.path().join(name).display().to_string(),
            hash: format!("sha256:fixture-{name}"),
            probe: Some(json!({
                "kind":"video","width":1920,"height":1080,"duration_ms":2000,"has_audio":true
            })),
            transcript: None,
            perception: None,
            proxy: None,
            filmstrip: None,
        };
        state
            .project
            .write()
            .await
            .as_mut()
            .unwrap()
            .record_import(None, asset, test_actor(), None)
            .unwrap();
    }

    let r = dispatch(
        &state,
        "edit.add_track",
        json!({"kind":"video","id":"v2"}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "add v2: {:?}", r.error);
    let r = dispatch(
        &state,
        "edit.add_track",
        json!({"kind":"video","id":"program"}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "add user program: {:?}", r.error);

    for (asset, track) in [("a1", "v1"), ("a2", "v2"), ("a1", "program")] {
        let r = dispatch(
            &state,
            "edit.insert",
            json!({"asset":asset,"track":track,"at_ms":0,"src_range_ms":[0,2000],"ripple":false}),
            test_actor(),
        )
        .await;
        assert!(r.ok, "insert {asset} on {track}: {:?}", r.error);
    }
    let user_program_clip = {
        let guard = state.project.read().await;
        match &guard
            .as_ref()
            .unwrap()
            .project
            .track("program")
            .unwrap()
            .clips[0]
        {
            cut_core::Clip::Media(m) => m.id.clone(),
            _ => unreachable!("program clip should be media"),
        }
    };

    let receipts = dir.path().join("mc.cutproj/receipts");
    std::fs::create_dir_all(&receipts).unwrap();
    for (asset, source, lufs) in [("a1", "cam1.mp4", -10.0), ("a2", "cam2.mp4", -20.0)] {
        engine_reports::write_engine_report(
            receipts.join(format!("{asset}.perception.json")),
            serde_json::to_string(&json!({
                "schema": "shellx-cut/perception/1",
                "asset_hash": "sha256:test",
                "source_path": source,
                "instruments_run": ["loudness"],
                "loudness": {
                    "integrated_lufs": lufs,
                    "true_peak_dbtp": -1.0,
                    "windows": [
                        {"at_ms": 0, "momentary_lufs": lufs},
                        {"at_ms": 1000, "momentary_lufs": lufs}
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();
    }

    let r = dispatch(
        &state,
        "edit.multicam_switch",
        json!({"tracks":["v1","v2"],"mode":"energy","min_shot_ms":250}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "multicam_switch: {:?}", r.error);
    let result = r.result.unwrap();
    assert_ne!(
        result["program_track"], "program",
        "multicam output must not collide with a user-owned program track"
    );

    let guard = state.project.read().await;
    let project = &guard.as_ref().unwrap().project;
    let user_track = project.track("program").expect("user program track kept");
    assert_eq!(user_track.clips.len(), 1, "user program clip kept");
    match &user_track.clips[0] {
        cut_core::Clip::Media(m) => assert_eq!(m.id, user_program_clip),
        _ => unreachable!("program clip should stay media"),
    }
    assert!(
        project
            .track(result["program_track"].as_str().unwrap())
            .is_some(),
        "new reserved multicam output track exists"
    );
}
