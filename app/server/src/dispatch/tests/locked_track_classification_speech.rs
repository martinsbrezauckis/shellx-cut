//! Live caption and transcript routes carry real locked-track refusals.
use super::*;

async fn project(state: &AppState, root: &std::path::Path, name: &str) {
    let created = dispatch(
        state,
        "project.create",
        json!({"name": name, "dir": root.join(format!("{name}.cutproj"))}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project fixture: {:?}", created.error);
}

async fn lock(state: &AppState, track: &str) {
    let result = dispatch(
        state,
        "edit.track_lock",
        json!({"track": track, "on": true}),
        test_actor(),
    )
    .await;
    assert!(result.ok, "lock fixture: {:?}", result.error);
}

async fn assert_unlocked(state: &AppState, verb: &str, args: Value) {
    let before = {
        let guard = state.project.read().await;
        serde_json::to_vec(&guard.as_ref().unwrap().project).unwrap()
    };
    let response = dispatch(state, verb, args, test_actor()).await;
    assert!(
        response.ok,
        "{verb} did not work on an unlocked equivalent: {:?}",
        response.error
    );
    assert!(
        response.op_ids.as_ref().is_some_and(|ids| !ids.is_empty()),
        "{verb} did not commit an edit"
    );
    let after = {
        let guard = state.project.read().await;
        serde_json::to_vec(&guard.as_ref().unwrap().project).unwrap()
    };
    assert_ne!(
        before, after,
        "{verb} was a no-op on the unlocked equivalent"
    );
}

async fn assert_locked(state: &AppState, verb: &str, args: Value, track: &str) {
    let before = {
        let guard = state.project.read().await;
        serde_json::to_vec(&guard.as_ref().unwrap().project).unwrap()
    };
    let response = dispatch(state, verb, args, test_actor()).await;
    assert!(!response.ok, "{verb} changed a locked {track}");
    let error = response
        .error
        .unwrap_or_else(|| panic!("{verb} omitted an error"));
    assert!(
        error.code == error_codes::CONFLICT || error.code == error_codes::GUARDRAIL,
        "{verb}: {error:?}"
    );
    assert!(
        error.cause.contains(track) && error.cause.contains("locked"),
        "{verb}: {error:?}"
    );
    let action = error.suggested_action.as_deref().unwrap_or_default();
    assert!(
        action.contains("edit.track_lock") && action.contains(track),
        "{verb}: {action}"
    );
    let after = {
        let guard = state.project.read().await;
        serde_json::to_vec(&guard.as_ref().unwrap().project).unwrap()
    };
    assert_eq!(before, after, "{verb} changed the project after refusal");
}

async fn timed_text_fixture() -> (tempfile::TempDir, AppState) {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, root.path(), "timed-text").await;
    let added = dispatch(&state, "captions.add_text", json!({"text": "A deliberately long timed text card for reflow", "range_ms": [1000, 5000], "position": "center"}), test_actor()).await;
    assert!(added.ok, "caption fixture: {:?}", added.error);
    (root, state)
}

#[tokio::test]
async fn caption_routes_refuse_a_locked_timed_text_track() {
    caption_routes_refuse_a_locked_timed_text_track_case().await;
}

#[path = "caption_style_application.rs"]
mod caption_style_application;

pub(super) async fn caption_routes_refuse_a_locked_timed_text_track_case() {
    for (verb, args) in [
        (
            "captions.add_text",
            json!({"text": "another card", "range_ms": [6000, 7000]}),
        ),
        ("captions.shift", json!({"offset_ms": 500})),
        ("captions.reflow", json!({"max_chars": 12})),
        (
            "captions.set_style",
            json!({"ref": "txt_center", "style": {"font": "Inter", "size": 48, "color": "#ffffff"}}),
        ),
        (
            "captions.apply_style",
            json!({"name": "bold pop", "ref": "txt_center"}),
        ),
    ] {
        let (_open_root, open) = timed_text_fixture().await;
        let (_locked_root, locked) = timed_text_fixture().await;
        lock(&locked, "txt1").await;
        assert_unlocked(&open, verb, args.clone()).await;
        assert_locked(&locked, verb, args, "txt1").await;
    }
}

#[tokio::test]
async fn caption_import_refuses_replacing_a_locked_caption_track() {
    caption_import_refuses_replacing_a_locked_caption_track_case().await;
}

pub(super) async fn caption_import_refuses_replacing_a_locked_caption_track_case() {
    let root = tempfile::tempdir().unwrap();
    let subtitles = root.path().join("captions.srt");
    std::fs::write(
        &subtitles,
        "1\n00:00:01,000 --> 00:00:02,000\nFirst caption\n",
    )
    .unwrap();
    let open = AppState::new();
    let locked = AppState::new();
    project(&open, root.path(), "open-import").await;
    project(&locked, root.path(), "locked-import").await;
    for state in [&open, &locked] {
        let initial = dispatch(
            state,
            "captions.import",
            json!({"path": subtitles}),
            test_actor(),
        )
        .await;
        assert!(initial.ok, "import fixture: {:?}", initial.error);
    }
    lock(&locked, "cap1").await;
    std::fs::write(
        &subtitles,
        "1\n00:00:01,000 --> 00:00:02,000\nChanged caption\n",
    )
    .unwrap();
    let args = json!({"path": subtitles, "replace": true});
    assert_unlocked(&open, "captions.import", args.clone()).await;
    assert_locked(&locked, "captions.import", args, "cap1").await;
}

async fn bulk_preview(state: &AppState, root: &std::path::Path) -> Value {
    project(state, root, "bulk").await;
    let added = dispatch(
        state,
        "captions.add_text",
        json!({"text": "teh caption", "range_ms": [0, 900]}),
        test_actor(),
    )
    .await;
    assert!(added.ok, "bulk fixture: {:?}", added.error);
    let preview = dispatch(
        state,
        "captions.bulk_preview",
        json!({"track": "txt1", "find": "teh", "replace_with": "the", "match_mode": "whole_word"}),
        test_actor(),
    )
    .await;
    assert!(preview.ok, "bulk preview fixture: {:?}", preview.error);
    let preview = preview.result.unwrap();
    assert_eq!(preview["affected_cue_count"], 1);
    preview
}

#[tokio::test]
async fn caption_bulk_apply_refuses_a_locked_preview_target() {
    caption_bulk_apply_refuses_a_locked_preview_target_case().await;
}

pub(super) async fn caption_bulk_apply_refuses_a_locked_preview_target_case() {
    let open_root = tempfile::tempdir().unwrap();
    let locked_root = tempfile::tempdir().unwrap();
    let open = AppState::new();
    let locked = AppState::new();
    let open_preview = bulk_preview(&open, open_root.path()).await;
    let _ = bulk_preview(&locked, locked_root.path()).await;
    lock(&locked, "txt1").await;
    // Locking advances revision, so a new preview is required for the locked project.
    let locked_preview = dispatch(
        &locked,
        "captions.bulk_preview",
        json!({"track": "txt1", "find": "teh", "replace_with": "the", "match_mode": "whole_word"}),
        test_actor(),
    )
    .await;
    assert!(
        locked_preview.ok,
        "locked preview fixture: {:?}",
        locked_preview.error
    );
    let locked_preview = locked_preview.result.unwrap();
    let args = |preview: &Value| json!({"preview_hash": preview["preview_hash"], "request_id": "locked-bulk-0001", "expected_revision": preview["project_revision"]});
    assert_unlocked(&open, "captions.bulk_apply", args(&open_preview)).await;
    assert_locked(
        &locked,
        "captions.bulk_apply",
        args(&locked_preview),
        "txt1",
    )
    .await;
}

async fn transcript_fixture() -> (tempfile::TempDir, AppState) {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, root.path(), "speech").await;
    {
        let mut guard = state.project.write().await;
        guard.as_mut().unwrap().record_import(
            Some("a1".into()),
            cut_core::Asset {
            full_file_digest: None,
                path: "/fixture/speech.mp4".into(),
                hash: "sha256:locked-transcript".into(),
                probe: Some(json!({"kind": "video", "width": 1920, "height": 1080, "duration_ms": 10000, "has_audio": true})),
                transcript: Some("receipts/a1.words.json".into()),
                perception: None,
                proxy: None,
                filmstrip: None,
            }, test_actor(), None,
        ).unwrap();
    }
    let receipts = root.path().join("speech.cutproj/receipts");
    std::fs::create_dir_all(&receipts).unwrap();
    std::fs::write(
        receipts.join("a1.words.json"),
        serde_json::to_vec(&json!({
            "asset": "a1", "model": "test", "language": "en",
            "words": [
                {"idx": 0, "word": "hello", "start_ms": 500, "end_ms": 800},
                {"idx": 1, "word": "world", "start_ms": 1000, "end_ms": 1300},
                {"idx": 2, "word": "this", "start_ms": 1500, "end_ms": 1800},
                {"idx": 3, "word": "is", "start_ms": 2000, "end_ms": 2300},
                {"idx": 4, "word": "take", "start_ms": 2500, "end_ms": 2800},
                {"idx": 5, "word": "one", "start_ms": 3000, "end_ms": 3300},
                {"idx": 6, "word": "hello", "start_ms": 5300, "end_ms": 5600},
                {"idx": 7, "word": "world", "start_ms": 5800, "end_ms": 6100},
                {"idx": 8, "word": "this", "start_ms": 6300, "end_ms": 6600},
                {"idx": 9, "word": "is", "start_ms": 6800, "end_ms": 7100},
                {"idx": 10, "word": "take", "start_ms": 7300, "end_ms": 7600},
                {"idx": 11, "word": "two", "start_ms": 7800, "end_ms": 8100}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    engine_reports::write_engine_report(
        receipts.join("a1.perception.json"),
        serde_json::to_string(&json!({
            "schema": "shellx-cut/perception/1",
            "asset_hash": "sha256:locked-transcript",
            "source_path": "speech.mp4",
            "instruments_run": ["silence"],
            "silences": [{"start_ms": 3700, "end_ms": 4700, "source": "both"}]
        }))
        .unwrap(),
    )
    .unwrap();
    for track in ["v1", "a1t"] {
        let inserted = dispatch(&state, "edit.insert", json!({"asset": "a1", "track": track, "at_ms": 0, "src_range_ms": [0, 10000], "ripple": false}), test_actor()).await;
        assert!(inserted.ok, "{track} fixture: {:?}", inserted.error);
    }
    (root, state)
}

#[tokio::test]
async fn transcript_routes_refuse_locked_media_tracks() {
    transcript_routes_refuse_locked_media_tracks_case().await;
}

pub(super) async fn transcript_routes_refuse_locked_media_tracks_case() {
    for (verb, args, track) in [
        (
            "transcript.cut_words",
            json!({"asset": "a1", "word_range": [0, 0]}),
            "v1",
        ),
        (
            "transcript.mute_words",
            json!({"asset": "a1", "word_range": [0, 0]}),
            "a1t",
        ),
        (
            "transcript.remove_fillers",
            json!({"asset": "a1", "lexicon": ["hello"]}),
            "v1",
        ),
        ("transcript.remove_retakes", json!({"asset": "a1"}), "v1"),
        (
            "transcript.assemble",
            json!({"asset": "a1", "word_ranges": [[0, 1]], "track": "v1", "audio_track": "a1t", "at_ms": 10000}),
            "v1",
        ),
        (
            "transcript.remove_silences",
            json!({"aggressiveness": "natural", "asset": "a1", "track": "v1"}),
            "v1",
        ),
    ] {
        let (_open_root, open) = transcript_fixture().await;
        let (_locked_root, locked) = transcript_fixture().await;
        lock(&locked, "v1").await;
        lock(&locked, "a1t").await;
        assert_unlocked(&open, verb, args.clone()).await;
        assert_locked(&locked, verb, args, track).await;
    }
}

#[tokio::test]
async fn generated_and_kinetic_captions_refuse_a_locked_caption_track() {
    generated_and_kinetic_captions_refuse_a_locked_caption_track_case().await;
}

pub(super) async fn generated_and_kinetic_captions_refuse_a_locked_caption_track_case() {
    let root = tempfile::tempdir().unwrap();
    let subtitles = root.path().join("source.srt");
    std::fs::write(
        &subtitles,
        "1\n00:00:01,000 --> 00:00:02,000\nDifferent source cue\n",
    )
    .unwrap();
    for (verb, args) in [
        ("captions.generate", json!({})),
        ("captions.kinetic", json!({"replace_static": true})),
    ] {
        let (_open_root, open) = transcript_fixture().await;
        let (_locked_root, locked) = transcript_fixture().await;
        for state in [&open, &locked] {
            let imported = dispatch(
                state,
                "captions.import",
                json!({"path": subtitles}),
                test_actor(),
            )
            .await;
            assert!(imported.ok, "caption fixture: {:?}", imported.error);
        }
        lock(&locked, "cap1").await;
        assert_unlocked(&open, verb, args.clone()).await;
        assert_locked(&locked, verb, args, "cap1").await;
    }
}

#[tokio::test]
async fn changing_a_style_used_by_locked_nested_captions_is_refused() {
    let (_root, state) = timed_text_fixture().await;
    {
        let mut guard = state.project.write().await;
        let project = &mut guard.as_mut().unwrap().project;
        let index = project.tracks.iter().position(|t| t.id == "txt1").unwrap();
        let mut nested = project.tracks[index].clone();
        nested.id = "nested-captions".into();
        nested.locked = true;
        for clip in &mut nested.clips {
            if let cut_core::Clip::Caption(caption) = clip {
                caption.style_ref = Some("main".into());
            }
        }
        project.nests.push(cut_core::Nest {
            id: "nest1".into(),
            name: Some("Interview".into()),
            tracks: vec![nested],
        });
        project.caption_styles.insert(
            "main".into(),
            serde_json::from_value(json!({"font":"Arial","size":24,"color":"#fff"})).unwrap(),
        );
    }
    let before = serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap();
    let result = dispatch(
        &state,
        "captions.set_style",
        json!({"ref":"main","style":{"font":"Arial","size":36,"color":"#fff"}}),
        test_actor(),
    )
    .await;
    let error = result.error.expect("locked nested caption style");
    assert_eq!(error.code, error_codes::CONFLICT);
    assert!(error.cause.contains("nested-captions"));
    assert_eq!(
        before,
        serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap()
    );
}

async fn assert_nested_style_refusal(verb: &str, args: Value, style: &str, create_existing: bool) {
    let (_root, state) = timed_text_fixture().await;
    {
        let mut guard = state.project.write().await;
        let project = &mut guard.as_mut().unwrap().project;
        let mut nested = project
            .tracks
            .iter()
            .find(|track| track.id == "txt1")
            .unwrap()
            .clone();
        nested.id = "nested-captions".into();
        nested.locked = true;
        for clip in &mut nested.clips {
            if let cut_core::Clip::Caption(caption) = clip {
                caption.style_ref = Some(style.into());
            }
        }
        project.nests.push(cut_core::Nest {
            id: "nest1".into(),
            name: Some("Interview".into()),
            tracks: vec![nested],
        });
        if create_existing {
            project.caption_styles.insert(
                style.into(),
                serde_json::from_value(json!({"font":"Arial","size":24,"color":"#fff"})).unwrap(),
            );
        } else {
            project.caption_styles.remove(style);
        }
    }
    let before = serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap();
    let result = dispatch(&state, verb, args, test_actor()).await;
    let error = result.error.expect("locked nested caption style");
    assert_eq!(error.code, error_codes::CONFLICT);
    assert!(error.cause.contains("nested-captions"));
    assert_eq!(
        before,
        serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap()
    );
}

#[tokio::test]
async fn applying_a_look_refuses_to_change_a_locked_nested_caption() {
    assert_nested_style_refusal(
        "captions.apply_style",
        json!({"name":"bold pop", "ref":"main"}),
        "main",
        true,
    )
    .await;
}

#[tokio::test]
async fn adding_text_refuses_to_create_a_style_used_by_a_locked_nested_caption() {
    assert_nested_style_refusal(
        "captions.add_text",
        json!({"text":"hello", "range_ms":[6000,7000], "position":"top"}),
        "txt_top",
        false,
    )
    .await;
}
