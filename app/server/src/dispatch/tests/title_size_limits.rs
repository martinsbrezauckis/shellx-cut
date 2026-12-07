use super::*;
use cut_core::{Actor, Asset, InverseOp, ProjectStore};

fn has_ffmpeg() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok()
}

fn assert_fixed_refusal(err: &cut_core::CutError, expected_fragment: &str) {
    assert_eq!(err.code, error_codes::INVALID_ARGS, "{err:?}");
    assert!(
        err.message.contains(expected_fragment),
        "expected {expected_fragment:?} in message, got: {err:?}"
    );
    let next = err
        .suggested_action
        .as_deref()
        .expect("refusal must include suggested_action");
    assert!(!next.trim().is_empty(), "empty suggested_action: {err:?}");
    // Keep plain sentences free of verb names so the person UI displays them verbatim.
    for verb in [
        "title.add",
        "title.update",
        "edit.add_shape",
        "shape.update",
        "captions.kinetic",
    ] {
        assert!(
            !err.message.contains(verb) && !next.contains(verb),
            "refusal must not leak verb name {verb}: {err:?}"
        );
    }
}

#[tokio::test]
async fn title_shape_kinetic_and_generate_routes_refuse_oversized_inputs() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let dir = root.path().join("limits.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "limits", "dir": dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let too_long_text = "x".repeat(16_001);

    // 1. title.add (preset + template) refuses oversized text, font_px, and template expansions.
    let err = dispatch(
        &state,
        "title.add",
        json!({"text": too_long_text, "range_ms": [0, 1000], "preset": "lower_third"}),
        test_actor(),
    )
    .await
    .error
    .expect("title.add preset >16,000 chars must refuse");
    assert_fixed_refusal(&err, "16,000-character");

    let err = dispatch(
        &state,
        "title.add",
        json!({"text": "w ".repeat(501), "range_ms": [0, 1000], "template": "word_pop"}),
        test_actor(),
    )
    .await
    .error
    .expect("title.add word_pop >128 visible layers must refuse");
    assert_fixed_refusal(&err, "128");

    let err = dispatch(
        &state,
        "title.add",
        json!({"text": "w ".repeat(501), "range_ms": [0, 1000], "template": "typewriter"}),
        test_actor(),
    )
    .await
    .error
    .expect("title.add typewriter >200,000 total chars must refuse");
    assert_fixed_refusal(&err, "200,000-character");

    let err = dispatch(
        &state,
        "title.add",
        json!({"text": "Big", "range_ms": [0, 1000], "font_px": 513.0}),
        test_actor(),
    )
    .await
    .error
    .expect("title.add >512 px must refuse");
    assert_fixed_refusal(&err, "512 px");

    // 2. edit.add_shape refuses oversized label text and font_px.
    let err = dispatch(
        &state,
        "edit.add_shape",
        json!({"shape": "rect", "range_ms": [0, 1000], "text": too_long_text}),
        test_actor(),
    )
    .await
    .error
    .expect("edit.add_shape label >16,000 chars must refuse");
    assert_fixed_refusal(&err, "16,000-character");

    let err = dispatch(
        &state,
        "edit.add_shape",
        json!({"shape": "rect", "range_ms": [0, 1000], "text": "Hi", "font_px": 513.0}),
        test_actor(),
    )
    .await
    .error
    .expect("edit.add_shape >512 px must refuse");
    assert_fixed_refusal(&err, "512 px");

    // 3. generate.preview refuses oversized title text.
    let err = dispatch(
        &state,
        "generate.preview",
        json!({
            "id": "builtin.lower-third.clean",
            "params": {"name": too_long_text}
        }),
        test_actor(),
    )
    .await
    .error
    .expect("generate.preview >16,000 chars must refuse");
    assert_fixed_refusal(&err, "16,000-character");

    // 4. captions.kinetic refuses >10,000 cues, >16,000-char cue, and font_px > 512.
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        let clips: Vec<cut_core::Clip> = (0..10_001)
            .map(|i| {
                cut_core::Clip::Caption(cut_core::CaptionClip {
                    id: format!("cap_{i}"),
                    range_ms: [i as u64 * 100, i as u64 * 100 + 80],
                    text: format!("w{i}"),
                    style_ref: None,
                })
            })
            .collect();
        store.project.tracks.push(cut_core::Track {
            id: "cap1".into(),
            kind: cut_core::TrackKind::Caption,
            clips,
            gain_db: 0.0,
            gain_windows: vec![],
            blend_mode: None,
            visible: true,
            locked: false,
            muted: false,
            solo: false,
            pan: 0.0,
        });
    }
    let err = dispatch(
        &state,
        "captions.kinetic",
        json!({"position": "bottom"}),
        test_actor(),
    )
    .await
    .error
    .expect("captions.kinetic >10000 cues must refuse");
    assert_fixed_refusal(&err, "10,000");

    let err = dispatch(
        &state,
        "captions.kinetic",
        json!({"range_ms": [0, 500], "font_px": 513.0}),
        test_actor(),
    )
    .await
    .error
    .expect("captions.kinetic >512 px must refuse");
    assert_fixed_refusal(&err, "512 px");

    // 5. title.update and shape.update refuse oversized edits when ffmpeg is available.
    if has_ffmpeg() {
        let added_title = dispatch(
            &state,
            "title.add",
            json!({"text": "Original", "range_ms": [0, 1000]}),
            test_actor(),
        )
        .await;
        assert!(added_title.ok, "{:?}", added_title.error);
        let title_clip = added_title.result.unwrap()["clip_id"]
            .as_str()
            .unwrap()
            .to_string();
        let err = dispatch(
            &state,
            "title.update",
            json!({"clip": title_clip, "text": too_long_text}),
            test_actor(),
        )
        .await
        .error
        .expect("title.update >16,000 chars must refuse");
        assert_fixed_refusal(&err, "16,000-character");

        let err = dispatch(
            &state,
            "title.update",
            json!({"clip": title_clip, "font_px": 513.0}),
            test_actor(),
        )
        .await
        .error
        .expect("title.update >512 px must refuse");
        assert_fixed_refusal(&err, "512 px");

        let added_shape = dispatch(
            &state,
            "edit.add_shape",
            json!({"shape": "rect", "range_ms": [0, 1000], "text": "Tag"}),
            test_actor(),
        )
        .await;
        assert!(added_shape.ok, "{:?}", added_shape.error);
        let shape_clip = added_shape.result.unwrap()["clip_id"]
            .as_str()
            .unwrap()
            .to_string();
        let err = dispatch(
            &state,
            "shape.update",
            json!({"clip": shape_clip, "label": too_long_text}),
            test_actor(),
        )
        .await
        .error
        .expect("shape.update >16,000 chars must refuse");
        assert_fixed_refusal(&err, "16,000-character");

        let err = dispatch(
            &state,
            "shape.update",
            json!({"clip": shape_clip, "font_px": 513.0}),
            test_actor(),
        )
        .await
        .error
        .expect("shape.update >512 px must refuse");
        assert_fixed_refusal(&err, "512 px");
    }
}

#[tokio::test]
async fn existing_project_with_oversized_saved_title_opens_and_exports_while_edits_enforce_limits()
{
    let root = tempfile::tempdir().unwrap();
    let mut store = ProjectStore::create(root.path(), "legacy-oversized-title", None).unwrap();
    let dir = store.dir.clone();
    let titles_dir = dir.join("titles");
    std::fs::create_dir_all(&titles_dir).unwrap();
    let mov_path = titles_dir.join("title_legacy00000001.mov");
    std::fs::write(&mov_path, b"legacy-title-mov-bytes").unwrap();
    let mov_hash = cut_core::store::hash_file(&mov_path).unwrap();

    let clip_id = {
        let (asset_id, _) = store
            .record_import(
                Some("a_title".into()),
                Asset {
                    full_file_digest: None,
                    path: mov_path.to_string_lossy().into_owned(),
                    hash: mov_hash,
                    probe: Some(json!({
                        "kind": "video",
                        "width": 1920,
                        "height": 1080,
                        "has_audio": false,
                        "has_video": true,
                        "duration_ms": 1000
                    })),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
        let op = store
            .apply_lowered(
                "title.add",
                json!({
                    "text": "L".repeat(1_200),
                    "font_px": 600.0,
                    "range_ms": [0, 1000],
                    "preset": "lower_third"
                }),
                Actor::system(),
                None,
                vec![
                    InverseOp {
                        verb: "edit.add_track".into(),
                        args: json!({"kind": "video", "id": "title1"}),
                    },
                    InverseOp {
                        verb: "edit.insert".into(),
                        args: json!({
                            "asset": asset_id,
                            "track": "title1",
                            "at_ms": 0,
                            "src_range_ms": [0, 1000],
                            "ripple": false
                        }),
                    },
                ],
                vec![],
            )
            .unwrap();
        op.effects
            .iter()
            .find_map(|e| e.detail.get("added_clip").and_then(|v| v.as_str()))
            .unwrap()
            .to_string()
    };

    // Existing saved project opens and dry-run renders without breaking while .mov is present.
    let state = AppState::new();
    let opened = dispatch(&state, "project.open", json!({"path": dir}), test_actor()).await;
    assert!(opened.ok, "legacy project must open: {:?}", opened.error);

    let proj_state = dispatch(&state, "project.state", json!({}), test_actor()).await;
    assert!(proj_state.ok, "{:?}", proj_state.error);
    let title_text = proj_state.result.unwrap()["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|t| t["clips"].as_array().unwrap())
        .find(|c| c["id"] == clip_id)
        .and_then(|c| c["title_text"].as_str())
        .map(str::to_string);
    assert_eq!(title_text.as_deref().map(str::len), Some(1_200));

    let dry_render = dispatch(
        &state,
        "render.final",
        json!({"dry_run": true, "hardware": "off"}),
        test_actor(),
    )
    .await;
    assert!(
        dry_render.ok,
        "dry-run render of existing project with saved .mov must succeed: {:?}",
        dry_render.error
    );

    // Updating the saved title without fixing its oversized font_px refuses cleanly.
    let bad_update = dispatch(
        &state,
        "title.update",
        json!({"clip": clip_id, "text": "Short now"}),
        test_actor(),
    )
    .await
    .error
    .expect("title.update keeping saved font_px > 512 must refuse");
    assert_fixed_refusal(&bad_update, "512 px");

    // Updating BOTH text and font_px into limits succeeds when ffmpeg is available.
    if has_ffmpeg() {
        let fixed = dispatch(
            &state,
            "title.update",
            json!({"clip": clip_id, "text": "Short now", "font_px": 48.0}),
            test_actor(),
        )
        .await;
        assert!(
            fixed.ok,
            "title.update bringing saved title within limits must succeed: {:?}",
            fixed.error
        );
    }

    // If the saved .mov is missing on disk, remake STILL succeeds for legacy oversized titles
    // (1,001 chars, 15,000 chars, and even over-limit 20,500 chars / 600 px) and exports cleanly.
    // Meanwhile, a malformed reversed range in recovered history refuses cleanly without panicking.
    let mut store_bad_range =
        ProjectStore::create(root.path(), "legacy-reversed-range", None).unwrap();
    let dir_bad_range = store_bad_range.dir.clone();
    std::fs::create_dir_all(dir_bad_range.join("titles")).unwrap();
    let bad_mov = dir_bad_range.join("titles/title_bad_range001.mov");
    {
        let (asset_id, _) = store_bad_range
            .record_import(
                Some("a_bad_range".into()),
                Asset {
                    full_file_digest: None,
                    path: bad_mov.to_string_lossy().into_owned(),
                    hash: "sha256:0000".into(),
                    probe: Some(json!({"kind": "video", "duration_ms": 1000})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
        store_bad_range
            .apply_lowered(
                "title.add",
                json!({"text": "Broken range", "range_ms": [1000, 500]}),
                Actor::system(),
                None,
                vec![
                    InverseOp {
                        verb: "edit.add_track".into(),
                        args: json!({"kind": "video", "id": "title1"}),
                    },
                    InverseOp {
                        verb: "edit.insert".into(),
                        args: json!({
                            "asset": asset_id,
                            "track": "title1",
                            "at_ms": 0,
                            "src_range_ms": [0, 1000],
                            "ripple": false
                        }),
                    },
                ],
                vec![],
            )
            .unwrap();
    }
    let state3 = AppState::new();
    let opened3 = dispatch(
        &state3,
        "project.open",
        json!({"path": dir_bad_range}),
        test_actor(),
    )
    .await;
    assert!(
        opened3.ok,
        "project with reversed saved range still opens: {:?}",
        opened3.error
    );
    let remake_err = crate::dispatch::edit_tools::ensure_overlay_movies(&state3)
        .await
        .expect_err("reversed saved title range must refuse without panicking");
    assert_eq!(remake_err.code, error_codes::NOT_FOUND);
    assert!(
        remake_err.message.contains("could not be drawn"),
        "expected plain remake refusal for reversed range, got: {remake_err:?}"
    );
}

#[tokio::test]
async fn captions_kinetic_refuses_2000_cues_x_1000_chars_early_and_accepts_total_budget() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let dir = root.path().join("kinetic-budget.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "kinetic-budget", "dir": dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let cue_text = "k".repeat(1_000);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        // Reverse order to prove early refusal runs before cloning/sorting.
        let clips: Vec<cut_core::Clip> = (0..2_000)
            .rev()
            .map(|i| {
                cut_core::Clip::Caption(cut_core::CaptionClip {
                    id: format!("cap_{i}"),
                    range_ms: [i as u64 * 100, i as u64 * 100 + 80],
                    text: cue_text.clone(),
                    style_ref: None,
                })
            })
            .collect();
        store.project.tracks.push(cut_core::Track {
            id: "cap1".into(),
            kind: cut_core::TrackKind::Caption,
            clips,
            gain_db: 0.0,
            gain_windows: vec![],
            blend_mode: None,
            visible: true,
            locked: false,
            muted: false,
            solo: false,
            pan: 0.0,
        });
    }

    let t0 = std::time::Instant::now();
    let err = dispatch(
        &state,
        "captions.kinetic",
        json!({"position": "bottom"}),
        test_actor(),
    )
    .await
    .error
    .expect("2,000 cues x 1,000 chars (2,000,000 total) must refuse");
    let elapsed = t0.elapsed();
    assert_fixed_refusal(&err, "200,000-character");
    assert!(
        elapsed < std::time::Duration::from_millis(500),
        "2,000 x 1,000 early refusal took too long: {elapsed:?}"
    );

    // 129 overlapping cues (within layer & char budgets, above 128 visible/frame) refuse early.
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        let cap_track = store
            .project
            .tracks
            .iter_mut()
            .find(|t| t.kind == cut_core::TrackKind::Caption)
            .unwrap();
        cap_track.clips = (0..129)
            .map(|i| {
                cut_core::Clip::Caption(cut_core::CaptionClip {
                    id: format!("ov_{i}"),
                    range_ms: [0, 1000],
                    text: "overlap".into(),
                    style_ref: None,
                })
            })
            .collect();
    }
    let err = dispatch(
        &state,
        "captions.kinetic",
        json!({"position": "bottom"}),
        test_actor(),
    )
    .await
    .error
    .expect("129 overlapping cues must refuse");
    assert_fixed_refusal(&err, "128");

    // At the exact 200,000-character total budget (200 cues x 1,000 chars), captions.kinetic accepts.
    if has_ffmpeg() {
        let state_ok = AppState::new();
        let dir_ok = root.path().join("kinetic-at-budget.cutproj");
        let created_ok = dispatch(
            &state_ok,
            "project.create",
            json!({"name": "kinetic-at-budget", "dir": dir_ok}),
            test_actor(),
        )
        .await;
        assert!(created_ok.ok, "{:?}", created_ok.error);
        let formatted = dispatch(
            &state_ok,
            "project.format",
            json!({"width": 320, "height": 180, "fps": 10}),
            test_actor(),
        )
        .await;
        assert!(formatted.ok, "{:?}", formatted.error);
        {
            let mut guard = state_ok.project.write().await;
            let store = guard.as_mut().unwrap();
            let clips: Vec<cut_core::Clip> = (0..200)
                .map(|i| {
                    cut_core::Clip::Caption(cut_core::CaptionClip {
                        id: format!("cap_{i}"),
                        range_ms: [i as u64 * 50, i as u64 * 50 + 40],
                        text: cue_text.clone(),
                        style_ref: None,
                    })
                })
                .collect();
            store.project.tracks.push(cut_core::Track {
                id: "cap1".into(),
                kind: cut_core::TrackKind::Caption,
                clips,
                gain_db: 0.0,
                gain_windows: vec![],
                blend_mode: None,
                visible: true,
                locked: false,
                muted: false,
                solo: false,
                pan: 0.0,
            });
        }
        let ok = dispatch(
            &state_ok,
            "captions.kinetic",
            json!({"position": "bottom"}),
            test_actor(),
        )
        .await;
        assert!(
            ok.ok,
            "200 cues x 1,000 chars = 200,000 total must succeed: {:?}",
            ok.error
        );
    }
}

#[tokio::test]
async fn legacy_1001_and_15000_char_titles_with_missing_mov_remake_and_export() {
    if !has_ffmpeg() {
        eprintln!("skipped: ffmpeg not found");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let video_path = root.path().join("bg.mp4");
    assert!(std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=320x180:r=30:d=1",
            "-pix_fmt",
            "yuv420p",
            "-y",
        ])
        .arg(&video_path)
        .status()
        .unwrap()
        .success());

    let state_seed = AppState::new();
    let dir = root.path().join("legacy-remake-export.cutproj");
    let created = dispatch(
        &state_seed,
        "project.create",
        json!({"name": "legacy-remake-export", "dir": dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let imported = dispatch(
        &state_seed,
        "media.import",
        json!({"path": video_path, "proxy": false}),
        test_actor(),
    )
    .await;
    assert!(imported.ok, "{:?}", imported.error);
    for _ in 0..600 {
        let ready = state_seed.project.read().await.as_ref().is_some_and(|s| {
            s.project.find_clip("c1").is_some()
                && s.project.assets.values().all(|a| a.probe.is_some())
        });
        if ready {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    drop(state_seed);

    let mut store = ProjectStore::open(&dir).unwrap();
    std::fs::create_dir_all(dir.join("titles")).unwrap();
    let cases = [
        (
            "a_1001",
            "title1",
            "title_legacy1001.mov",
            "A".repeat(1_001),
            48.0,
        ),
        (
            "a_15000",
            "title2",
            "title_legacy15000.mov",
            "B".repeat(15_000),
            48.0,
        ),
        (
            "a_over",
            "title3",
            "title_legacyover.mov",
            "C".repeat(15_000),
            600.0,
        ),
    ];
    let mut mov_paths = Vec::new();
    for (asset_name, track_id, file_name, text, font_px) in &cases {
        let mov = dir.join("titles").join(file_name);
        mov_paths.push(mov.clone());
        let (asset_id, _) = store
            .record_import(
                Some((*asset_name).into()),
                Asset {
                    full_file_digest: None,
                    path: mov.to_string_lossy().into_owned(),
                    hash: "sha256:0000".into(),
                    probe: Some(json!({
                        "kind": "video",
                        "width": 320,
                        "height": 180,
                        "has_audio": false,
                        "has_video": true,
                        "duration_ms": 100
                    })),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
        store
            .apply_lowered(
                "title.add",
                json!({"text": text, "font_px": font_px, "range_ms": [0, 100], "preset": "lower_third"}),
                Actor::system(),
                None,
                vec![
                    InverseOp {
                        verb: "edit.add_track".into(),
                        args: json!({"kind": "video", "id": track_id}),
                    },
                    InverseOp {
                        verb: "edit.insert".into(),
                        args: json!({
                            "asset": asset_id,
                            "track": track_id,
                            "at_ms": 0,
                            "src_range_ms": [0, 100],
                            "ripple": false
                        }),
                    },
                ],
                vec![],
            )
            .unwrap();
    }
    drop(store);

    let state = AppState::new();
    let opened = dispatch(&state, "project.open", json!({"path": dir}), test_actor()).await;
    assert!(opened.ok, "legacy project must open: {:?}", opened.error);

    let rf = dispatch(
        &state,
        "render.final",
        json!({"hardware": "off", "preset": "draft"}),
        test_actor(),
    )
    .await;
    assert!(rf.ok, "render.final start must succeed: {:?}", rf.error);
    let rf_res = rf.result.unwrap();
    let render_id = rf_res["render_id"].as_str().unwrap().to_string();
    let rf_job = wait_job(&state, rf_res["job_id"].as_str().unwrap(), 120).await;
    assert_eq!(
        rf_job.state,
        crate::jobs::JobState::Done,
        "render.final job failed: {rf_job:?}"
    );

    for mov in &mov_paths {
        assert!(
            mov.is_file(),
            "missing legacy title movie was not remade: {}",
            mov.display()
        );
    }
    let exported = dir.join("exports").join(format!("{render_id}.mp4"));
    assert!(
        exported.is_file() && std::fs::metadata(&exported).unwrap().len() > 0,
        "real export mp4 missing or empty: {}",
        exported.display()
    );
}

/// Round 3 (A): the per-word kinetic route must refuse a huge transcript receipt
/// before cloning its words. The transcript has 200,000 words that all map to the
/// timeline; only 10,000 placements may ever be cloned.
#[tokio::test]
async fn captions_kinetic_per_word_refuses_huge_transcript_before_cloning() {
    let dir = tempfile::tempdir().unwrap();
    let state = narrowing_fixture(dir.path()).await;
    let receipts = dir.path().join("t.cutproj/receipts");
    std::fs::create_dir_all(&receipts).unwrap();
    let words: Vec<serde_json::Value> = (0..200_000u64)
        .map(|i| json!({"idx": i, "word": "w", "start_ms": 5000 + i % 4000, "end_ms": 5001 + i % 4000}))
        .collect();
    std::fs::write(
        receipts.join("a1.words.json"),
        serde_json::to_string(
            &json!({"asset": "a1", "model": "test", "language": "en", "words": words}),
        )
        .unwrap(),
    )
    .unwrap();
    update_asset(&state, "a1", |asset| {
        asset.transcript = Some("receipts/a1.words.json".into())
    })
    .await
    .unwrap();

    captions::HARVEST_CLONES.with(|c| c.set(0));
    let t0 = std::time::Instant::now();
    let err = dispatch(
        &state,
        "captions.kinetic",
        json!({"per_word": true}),
        test_actor(),
    )
    .await
    .error
    .expect("200,000 word placements must refuse");
    let elapsed = t0.elapsed();
    assert_eq!(err.code, error_codes::INVALID_ARGS, "{err:?}");
    assert!(err.message.contains("10,000"), "{err:?}");
    assert!(err
        .suggested_action
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty()));
    let clones = captions::HARVEST_CLONES.with(|c| c.get());
    assert!(
        clones <= 10_000,
        "harvest cloned {clones} words before refusing; the budget allows 10,000"
    );
    eprintln!("per-word refusal: {clones} clones, {elapsed:?}");

    // A range that selects only a few words is not refused: the budget counts
    // the selected placements, not the receipt.
    let ok = dispatch(
        &state,
        "captions.kinetic",
        json!({"per_word": true, "range_ms": [5000, 5001]}),
        test_actor(),
    )
    .await;
    assert!(
        ok.error
            .as_ref()
            .is_none_or(|e| !e.message.contains("10,000")),
        "narrow range must not hit the cue budget: {:?}",
        ok.error
    );
}

/// Round 3/4 (B): a saved title whose missing movie would exceed the fixed
/// shaping budget (1920x1080, 120 fps, 600 s, 10,000 chars = 720M scalar-frames)
/// is refused with the fixed message by the remake; the project still opens and
/// keeps the title.
#[tokio::test]
async fn saved_title_over_the_draw_budget_keeps_the_project_and_shows_the_fixed_refusal() {
    if !has_ffmpeg() {
        eprintln!("skipped: ffmpeg not found");
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let video_path = root.path().join("bg.mp4");
    assert!(std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=320x180:r=30:d=1",
            "-pix_fmt",
            "yuv420p",
            "-y"
        ])
        .arg(&video_path)
        .status()
        .unwrap()
        .success());
    let state_seed = AppState::new();
    let dir = root.path().join("over-budget.cutproj");
    let created = dispatch(
        &state_seed,
        "project.create",
        json!({"name": "over-budget", "dir": dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let imported = dispatch(
        &state_seed,
        "media.import",
        json!({"path": video_path, "proxy": false}),
        test_actor(),
    )
    .await;
    assert!(imported.ok, "{:?}", imported.error);
    for _ in 0..600 {
        let ready = state_seed.project.read().await.as_ref().is_some_and(|s| {
            s.project.find_clip("c1").is_some()
                && s.project.assets.values().all(|a| a.probe.is_some())
        });
        if ready {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let formatted = dispatch(
        &state_seed,
        "project.format",
        json!({"width": 1920, "height": 1080, "fps": 120}),
        test_actor(),
    )
    .await;
    assert!(formatted.ok, "{:?}", formatted.error);
    drop(state_seed);

    let mut store = ProjectStore::open(&dir).unwrap();
    std::fs::create_dir_all(dir.join("titles")).unwrap();
    let mov = dir.join("titles").join("title_overbudget.mov");
    let (asset_id, _) = store
        .record_import(
            Some("a_budget".into()),
            Asset {
                full_file_digest: None,
                path: mov.to_string_lossy().into_owned(),
                hash: "sha256:0000".into(),
                probe: Some(json!({"kind": "video", "width": 1920, "height": 1080, "has_audio": false, "has_video": true, "duration_ms": 600000})),
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
            Actor::system(),
            None,
        )
        .unwrap();
    store
        .apply_lowered(
            "title.add",
            json!({"text": "x".repeat(10_000), "font_px": 48.0, "range_ms": [0, 600000], "preset": "lower_third"}),
            Actor::system(),
            None,
            vec![
                InverseOp { verb: "edit.add_track".into(), args: json!({"kind": "video", "id": "title1"}) },
                InverseOp {
                    verb: "edit.insert".into(),
                    args: json!({"asset": asset_id, "track": "title1", "at_ms": 0, "src_range_ms": [0, 600000], "ripple": false}),
                },
            ],
            vec![],
        )
        .unwrap();
    drop(store);

    let state = AppState::new();
    let opened = dispatch(&state, "project.open", json!({"path": dir}), test_actor()).await;
    assert!(opened.ok, "the project must still open: {:?}", opened.error);
    assert!(!mov.exists(), "nothing may be drawn for a refused title");
    assert!(
        state
            .project
            .read()
            .await
            .as_ref()
            .unwrap()
            .project
            .find_clip("c1")
            .is_some(),
        "the project keeps its clips"
    );
    let rf = dispatch(
        &state,
        "render.final",
        json!({"hardware": "off", "preset": "draft"}),
        test_actor(),
    )
    .await;
    let text = if let Some(error) = &rf.error {
        assert_fixed_refusal(error, "too much text");
        format!("{error:?}")
    } else {
        let job = wait_job(
            &state,
            rf.result.as_ref().unwrap()["job_id"].as_str().unwrap(),
            120,
        )
        .await;
        format!("{job:?}")
    };
    assert!(
        text.contains("too much text"),
        "export must show the fixed message: {text}"
    );
    assert!(!mov.exists());
}

/// Round 4 (B): a realistic 20-minute 1080p/30 per-word kinetic caption of
/// 3,000 words harvests and prepares without hitting the layer or shaping caps.
#[tokio::test]
async fn captions_kinetic_per_word_20_min_3000_words_harvests_and_prepares() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let dir = root.path().join("long-kinetic.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "long-kinetic", "dir": dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let formatted = dispatch(
        &state,
        "project.format",
        json!({"width": 1920, "height": 1080, "fps": 30}),
        test_actor(),
    )
    .await;
    assert!(formatted.ok, "{:?}", formatted.error);

    let media = root.path().join("long.mp4");
    std::fs::write(&media, b"stub").unwrap();
    let imp = dispatch(&state, "media.import", json!({"path": media}), test_actor()).await;
    assert!(imp.ok, "{:?}", imp.error);
    let ins = dispatch(
        &state,
        "edit.insert",
        json!({"asset": "a1", "track": "a1t", "at_ms": 0, "src_range_ms": [0, 1_200_000], "ripple": false}),
        test_actor(),
    )
    .await;
    assert!(ins.ok, "{:?}", ins.error);

    let receipts = dir.join("receipts");
    std::fs::create_dir_all(&receipts).unwrap();
    let words: Vec<serde_json::Value> = (0..3_000u64)
        .map(|i| json!({"idx": i, "word": format!("word{i}"), "start_ms": i * 400, "end_ms": i * 400 + 350}))
        .collect();
    std::fs::write(
        receipts.join("a1.words.json"),
        serde_json::to_string(
            &json!({"asset": "a1", "model": "test", "language": "en", "words": words}),
        )
        .unwrap(),
    )
    .unwrap();
    update_asset(&state, "a1", |asset| {
        asset.transcript = Some("receipts/a1.words.json".into())
    })
    .await
    .unwrap();

    let harvested = captions::harvest_timeline_words_bounded(&state, None, true)
        .await
        .expect("20-min 3,000-word transcript must harvest without refusal");
    assert_eq!(harvested.len(), 3_000);

    let dur = 1_200_000u64;
    let norm: Vec<(f64, f64, String)> = harvested
        .iter()
        .map(|(cs, ce, text)| {
            (
                *cs as f64 / dur as f64,
                *ce as f64 / dur as f64,
                text.clone(),
            )
        })
        .collect();
    let spec = cut_media::title::kinetic(&norm, 1920, 1080, 30, dur, "#FFFFFF", 81.0, 0.78);
    assert!(
        cut_media::title::PreparedTitle::new(&spec).is_ok(),
        "20-min 3,000-word kinetic spec must prepare cleanly"
    );
}
