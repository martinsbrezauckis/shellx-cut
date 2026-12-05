//! Lock refusals in edit commands that resolve their target before a core edit.

use super::*;

async fn project(name: &str) -> (tempfile::TempDir, AppState) {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":name, "dir":root.path().join(format!("{name}.cutproj"))}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project setup: {:?}", created.error);
    (root, state)
}

async fn refuse_then_apply(state: &AppState, verb: &str, args: Value, track: &str) {
    let locked = dispatch(
        state,
        "edit.track_lock",
        json!({"track":track, "on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "lock setup for {verb}: {:?}", locked.error);
    let (before, log) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        (store.project.clone(), store.log.read_all().unwrap())
    };
    let refused = dispatch(state, verb, args.clone(), test_actor()).await;
    assert!(!refused.ok, "{verb} changed locked track {track}");
    let error = refused.error.unwrap();
    assert!(
        matches!(error.code.as_str(), "conflict" | "guardrail")
            && error.cause.contains(track)
            && error.cause.contains("locked"),
        "{verb}: expected lock refusal, got {error:?}"
    );
    assert!(
        error.suggested_action.as_deref().is_some_and(|action| {
            action.contains("edit.track_lock") && action.contains("on:false")
        }),
        "{verb}: {error:?}"
    );
    {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert_eq!(store.project, before, "{verb} changed project on refusal");
        assert_eq!(
            store.log.read_all().unwrap(),
            log,
            "{verb} appended op on refusal"
        );
    }
    let unlocked = dispatch(
        state,
        "edit.track_lock",
        json!({"track":track, "on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "unlock setup for {verb}: {:?}", unlocked.error);
    let applied = dispatch(state, verb, args, test_actor()).await;
    assert!(
        applied.ok,
        "{verb} failed after unlock: {:?}",
        applied.error
    );
    if verb == "edit.multicam_switch" {
        // This orchestrator returns a summary without top-level op_ids. Its
        // successful insert steps are durable operations on the program track.
        assert_eq!(
            applied
                .result
                .as_ref()
                .and_then(|value| value["status"].as_str()),
            Some("ok"),
            "{verb} reported a failed step after unlock: {applied:?}"
        );
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert!(
            store
                .project
                .track(track)
                .is_some_and(|t| !t.clips.is_empty()),
            "{verb} placed no shot on {track} after unlock"
        );
        assert!(
            store.log.read_all().unwrap().len() > log.len() + 1,
            "{verb} recorded no program edits after unlock"
        );
    } else {
        assert!(
            applied.op_ids.as_ref().is_some_and(|ids| !ids.is_empty()),
            "{verb} had no edit after unlock"
        );
    }
}

async fn two_linked_clips(state: &AppState) {
    {
        let mut guard = state.project.write().await;
        guard
            .as_mut()
            .unwrap()
            .record_import(
                Some("a1".into()),
                cut_core::Asset {
                    full_file_digest: None,
                    path: "/fixture/linked.mp4".into(),
                    hash: "sha256:linked".into(),
                    probe: Some(json!({"kind":"video", "duration_ms":8_000, "has_audio":true})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                test_actor(),
                None,
            )
            .unwrap();
    }
    for (track, at_ms, range) in [
        ("v1", 0, [0, 2_000]),
        ("v1", 2_000, [2_000, 4_000]),
        ("a1t", 0, [0, 2_000]),
        ("a1t", 2_000, [2_000, 4_000]),
    ] {
        let inserted = dispatch(
            state,
            "edit.insert",
            json!({"asset":"a1", "track":track, "at_ms":at_ms, "src_range_ms":range, "ripple":false}),
            test_actor(),
        )
        .await;
        assert!(
            inserted.ok,
            "linked clip setup on {track}: {:?}",
            inserted.error
        );
    }
}

#[tokio::test]
async fn split_edit_refuses_a_locked_audio_pair() {
    split_edit_refuses_a_locked_audio_pair_case().await;
}

pub(super) async fn split_edit_refuses_a_locked_audio_pair_case() {
    let (_root, state) = project("split-edit-lock").await;
    two_linked_clips(&state).await;
    refuse_then_apply(
        &state,
        "edit.split_edit",
        json!({"at_ms":2_000, "kind":"l", "offset_ms":100, "video_track":"v1", "audio_track":"a1t"}),
        "a1t",
    )
    .await;
}

#[tokio::test]
async fn saved_grade_refuses_a_locked_target() {
    saved_grade_refuses_a_locked_target_case().await;
}

pub(super) async fn saved_grade_refuses_a_locked_target_case() {
    let (_root, state) = project("grade-apply-lock").await;
    two_linked_clips(&state).await;
    let graded = dispatch(
        &state,
        "edit.grade",
        json!({"clip":"c1", "brightness":0.2}),
        test_actor(),
    )
    .await;
    assert!(graded.ok, "grade setup: {:?}", graded.error);
    let saved = dispatch(
        &state,
        "grade.save",
        json!({"clip":"c1", "name":"warm"}),
        test_actor(),
    )
    .await;
    assert!(saved.ok, "preset setup: {:?}", saved.error);
    refuse_then_apply(
        &state,
        "grade.apply",
        json!({"clip":"c2", "name":"warm"}),
        "v1",
    )
    .await;
}

#[tokio::test]
async fn updating_a_placed_title_or_shape_refuses_its_locked_track() {
    updating_a_placed_title_or_shape_refuses_its_locked_track_case().await;
}

pub(super) async fn updating_a_placed_title_or_shape_refuses_its_locked_track_case() {
    for (name, add_verb, add_args, update_verb, update_args) in [
        (
            "title-update-lock",
            "title.add",
            json!({"text":"Before", "range_ms":[0,1_000]}),
            "title.update",
            json!({"text":"After"}),
        ),
        (
            "shape-update-lock",
            "edit.add_shape",
            json!({"shape":"rect", "range_ms":[0,1_000]}),
            "shape.update",
            json!({"label":"After", "fill":"#00FF00"}),
        ),
    ] {
        let (_root, state) = project(name).await;
        let added = dispatch(&state, add_verb, add_args, test_actor()).await;
        assert!(added.ok, "{add_verb} setup: {:?}", added.error);
        let result = added.result.unwrap();
        let clip = result["clip_id"].as_str().unwrap();
        let track = result["title_track"]
            .as_str()
            .or_else(|| result["shape_track"].as_str())
            .unwrap();
        let mut args = update_args;
        args["clip"] = json!(clip);
        refuse_then_apply(&state, update_verb, args, track).await;
    }
}

#[tokio::test]
async fn auto_zoom_refuses_a_locked_clip_after_resolving_real_word_facts() {
    auto_zoom_refuses_a_locked_clip_after_resolving_real_word_facts_case().await;
}

pub(super) async fn auto_zoom_refuses_a_locked_clip_after_resolving_real_word_facts_case() {
    let (root, state) = project("auto-zoom-lock").await;
    two_linked_clips(&state).await;
    engine_reports::write_engine_report(
        root.path()
            .join("auto-zoom-lock.cutproj/receipts/a1.perception.json"),
        serde_json::to_string(&json!({
            "schema":"shellx-cut/perception/1", "asset_hash":"", "source_path":"linked.mp4",
            "instruments_run":["words"], "silences":[],
            "words":{"asset":"a1", "model":"test", "language":"en", "words":[
                {"idx":0, "word":"hello", "start_ms":500, "end_ms":800},
                {"idx":1, "word":"there", "start_ms":900, "end_ms":1_200}
            ]}
        }))
        .unwrap(),
    )
    .unwrap();
    refuse_then_apply(
        &state,
        "edit.auto_zoom",
        json!({"clip":"c1", "trigger":"transcript"}),
        "v1",
    )
    .await;
}

#[tokio::test]
async fn color_samplers_refuse_a_locked_target_after_decoding_a_real_frame() {
    color_samplers_refuse_a_locked_target_after_decoding_a_real_frame_case().await;
}

pub(super) async fn color_samplers_refuse_a_locked_target_after_decoding_a_real_frame_case() {
    for (verb, args) in [
        ("edit.auto_balance", json!({"clip":"c1"})),
        ("edit.color_match", json!({"clip":"c1", "reference":"c2"})),
    ] {
        let (root, state) = project("color-lock").await;
        let source = root.path().join("color.mp4");
        let status = std::process::Command::new(cut_media::ffmpeg::ffmpeg_bin())
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x180:rate=30:duration=4")
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&source)
            .status()
            .expect("ffmpeg source fixture");
        assert!(status.success(), "video source fixture");
        {
            let mut guard = state.project.write().await;
            guard
                .as_mut()
                .unwrap()
                .record_import(
                    Some("a1".into()),
                    cut_core::Asset {
                        full_file_digest: None,
                        path: source.display().to_string(),
                        hash: cut_core::hash_file(&source).unwrap(),
                        probe: Some(
                            json!({"kind":"video", "duration_ms":4_000, "width":320, "height":180}),
                        ),
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    test_actor(),
                    None,
                )
                .unwrap();
        }
        for (at_ms, range) in [(0, [0, 2_000]), (2_000, [2_000, 4_000])] {
            let inserted = dispatch(
                &state,
                "edit.insert",
                json!({"asset":"a1", "track":"v1", "at_ms":at_ms, "src_range_ms":range, "ripple":false}),
                test_actor(),
            )
            .await;
            assert!(inserted.ok, "color clip setup: {:?}", inserted.error);
        }
        refuse_then_apply(&state, verb, args, "v1").await;
    }
}

#[tokio::test]
async fn multicamera_rebuild_refuses_a_locked_program_track() {
    multicamera_rebuild_refuses_a_locked_program_track_case().await;
}

pub(super) async fn multicamera_rebuild_refuses_a_locked_program_track_case() {
    let (root, state) = project("multicam-lock").await;
    two_linked_clips(&state).await;
    for id in ["v2", "__mc_program"] {
        let added = dispatch(
            &state,
            "edit.add_track",
            json!({"kind":"video", "id":id}),
            test_actor(),
        )
        .await;
        assert!(added.ok, "{id} setup: {:?}", added.error);
    }
    let second = dispatch(
        &state,
        "edit.insert",
        json!({"asset":"a1", "track":"v2", "at_ms":0, "src_range_ms":[0,4_000], "ripple":false}),
        test_actor(),
    )
    .await;
    assert!(second.ok, "second camera setup: {:?}", second.error);
    engine_reports::write_engine_report(
        root.path()
            .join("multicam-lock.cutproj/receipts/a1.perception.json"),
        serde_json::to_string(&json!({
            "schema":"shellx-cut/perception/1", "asset_hash":"", "source_path":"linked.mp4",
            "instruments_run":["loudness"],
            "loudness":{"integrated_lufs":-12.0, "true_peak_dbtp":-1.0,
                "windows":[
                    {"at_ms":0, "momentary_lufs":-12.0},
                    {"at_ms":1_000, "momentary_lufs":-12.0},
                    {"at_ms":2_000, "momentary_lufs":-12.0},
                    {"at_ms":3_000, "momentary_lufs":-12.0}
                ]}
        }))
        .unwrap(),
    )
    .unwrap();
    refuse_then_apply(
        &state,
        "edit.multicam_switch",
        json!({"tracks":["v1", "v2"], "mode":"energy", "min_shot_ms":250}),
        "__mc_program",
    )
    .await;
}
