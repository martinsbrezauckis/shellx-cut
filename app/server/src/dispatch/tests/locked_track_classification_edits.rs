//! Real dispatch refusals for commands that lower into guarded timeline edits.

use super::*;

async fn locked_edit_fixture(lock_track: &str, title_track: bool) -> (tempfile::TempDir, AppState) {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"locked-composite", "dir":root.path().join("locked-composite.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project setup: {:?}", created.error);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        for (id, kind) in [("a1", "video"), ("a2", "audio")] {
            store
                .record_import(
                    Some(id.into()),
                    cut_core::Asset {
                        full_file_digest: None,
                        path: format!("/fixture/{id}.mp4"),
                        hash: format!("sha256:{id}"),
                        probe: Some(json!({"kind":kind, "duration_ms":8_000, "has_audio":true})),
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
    }
    for args in [
        json!({"asset":"a1", "track":"v1", "at_ms":0, "src_range_ms":[0,2_000], "ripple":false}),
        json!({"asset":"a1", "track":"v1", "at_ms":2_000, "src_range_ms":[2_000,4_000], "ripple":false}),
        json!({"asset":"a2", "track":"a1t", "at_ms":0, "src_range_ms":[0,4_000], "ripple":false}),
    ] {
        let inserted = dispatch(&state, "edit.insert", args, test_actor()).await;
        assert!(inserted.ok, "clip setup: {:?}", inserted.error);
    }
    if title_track {
        let added = dispatch(
            &state,
            "edit.add_track",
            json!({"kind":"video", "id":"title1"}),
            test_actor(),
        )
        .await;
        assert!(added.ok, "title track setup: {:?}", added.error);
    }
    let marker = dispatch(
        &state,
        "edit.add_marker",
        json!({"at_ms":1_000, "label":"beat"}),
        test_actor(),
    )
    .await;
    assert!(marker.ok, "beat setup: {:?}", marker.error);
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":lock_track, "on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "lock setup: {:?}", locked.error);
    (root, state)
}

#[tokio::test]
async fn composite_edits_refuse_a_locked_destination_without_changing_the_project() {
    composite_edits_refuse_a_locked_destination_without_changing_the_project_case().await;
}

pub(super) async fn composite_edits_refuse_a_locked_destination_without_changing_the_project_case()
{
    let cases = [
        (
            "edit.paste",
            json!({"clip":"c1", "to_track":"v1", "at_ms":4_000, "link_audio":false, "ripple":false}),
            "v1",
            false,
        ),
        (
            "edit.slide",
            json!({"clip":"c1", "edge":"left"}),
            "v1",
            false,
        ),
        (
            "edit.paste_attributes",
            json!({"from_clip":"c1", "to_clips":["c2"], "which":["speed"]}),
            "v1",
            false,
        ),
        (
            "edit.cut_to_beat",
            json!({"track":"v1", "mode":"split"}),
            "v1",
            false,
        ),
        (
            "edit.split_at_scenes",
            json!({"asset":"a1", "track":"v1", "min_shot_ms":100}),
            "v1",
            false,
        ),
        ("edit.trim_edges", json!({}), "v1", false),
        ("audio.cleanup_voice", json!({"track":"a1t"}), "a1t", false),
        (
            "audio.add_music",
            json!({"asset":"a2", "track":"a1t", "at_ms":4_000, "src_range_ms":[0,1_000], "duck":false, "beat_markers":false}),
            "a1t",
            false,
        ),
        (
            "edit.insert_linked",
            json!({"asset":"a1", "at_ms":4_000, "video_track":"v1", "audio_track":"a1t", "src_range_ms":[0,1_000], "ripple":false}),
            "a1t",
            false,
        ),
        (
            "title.add",
            json!({"text":"Title", "range_ms":[0,1_000]}),
            "title1",
            true,
        ),
        (
            "edit.add_shape",
            json!({"shape":"rect", "range_ms":[0,1_000]}),
            "title1",
            true,
        ),
    ];
    for (verb, args, track, title_track) in cases {
        let (root, state) = locked_edit_fixture(track, title_track).await;
        if verb == "edit.split_at_scenes" {
            engine_reports::write_engine_report(
                root.path()
                    .join("locked-composite.cutproj/receipts/a1.perception.json"),
                serde_json::to_string(&json!({
                    "schema":"shellx-cut/perception/1", "asset_hash":"", "source_path":"a1.mp4",
                    "instruments_run":["scenes"], "silences":[],
                    "scenes":[{"at_ms":1_000}], "black_spans":[],
                    "frozen_spans":[], "content_bbox":null
                }))
                .unwrap(),
            )
            .unwrap();
        }
        if verb == "edit.trim_edges" {
            std::fs::write(
                root.path()
                    .join("locked-composite.cutproj/receipts/a1.words.json"),
                serde_json::to_vec(&json!({
                    "asset":"a1", "model":"test", "language":"en",
                    "words":[
                        {"idx":0, "word":"first", "start_ms":1_000, "end_ms":1_200},
                        {"idx":1, "word":"last", "start_ms":2_800, "end_ms":3_000}
                    ]
                }))
                .unwrap(),
            )
            .unwrap();
            update_asset(&state, "a1", |asset| {
                asset.transcript = Some("receipts/a1.words.json".into());
            })
            .await
            .unwrap();
        }
        let (before_project, before_log) = {
            let guard = state.project.read().await;
            let store = guard.as_ref().unwrap();
            (store.project.clone(), store.log.read_all().unwrap())
        };
        let refused = dispatch(&state, verb, args.clone(), test_actor()).await;
        assert!(!refused.ok, "{verb} changed a locked track");
        let error = refused.error.expect("locked-track refusal");
        assert!(
            matches!(error.code.as_str(), "conflict" | "guardrail"),
            "{verb}: expected locked-track refusal, got {error:?}"
        );
        assert!(
            error.cause.contains(track) && error.cause.contains("locked"),
            "{verb}: {error:?}"
        );
        assert!(
            error
                .suggested_action
                .as_deref()
                .is_some_and(
                    |action| action.contains("edit.track_lock") && action.contains("on:false")
                ),
            "{verb}: {error:?}"
        );
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert_eq!(
            store.project, before_project,
            "{verb} changed project despite refusal"
        );
        assert_eq!(
            store.log.read_all().unwrap(),
            before_log,
            "{verb} appended an op despite refusal"
        );
        drop(guard);
        let unlocked = dispatch(
            &state,
            "edit.track_lock",
            json!({"track":track, "on":false}),
            test_actor(),
        )
        .await;
        assert!(unlocked.ok, "unlock setup for {verb}: {:?}", unlocked.error);
        let applied = dispatch(&state, verb, args, test_actor()).await;
        assert!(
            applied.ok,
            "{verb} did not work after unlock: {:?}",
            applied.error
        );
    }
}

#[tokio::test]
async fn gain_and_duck_refuse_locked_audio_before_duck_reads_speech() {
    for (verb, args) in [
        ("edit.gain", json!({"track":"a1t","db":-6.0})),
        (
            "edit.duck",
            json!({"music_track":"a1t","against_track":"missing","db":-6.0}),
        ),
    ] {
        let (_root, state) = locked_edit_fixture("a1t", false).await;
        let before =
            serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap();
        let result = dispatch(&state, verb, args, test_actor()).await;
        let error = result.error.expect("locked audio track");
        assert_eq!(error.code, error_codes::CONFLICT, "{verb}: {error:?}");
        assert!(error.cause.contains("a1t"));
        assert!(error.suggested_action.unwrap().contains("edit.track_lock"));
        assert_eq!(
            before,
            serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap()
        );
    }
}

#[tokio::test]
async fn media_remove_refuses_nested_only_media_uses() {
    let (_root, state) = locked_edit_fixture("a1t", false).await;
    {
        let mut guard = state.project.write().await;
        let project = &mut guard.as_mut().unwrap().project;
        let mut nested = project.track("v1").unwrap().clone();
        nested.id = "nested-video".into();
        nested.locked = true;
        project.track_mut("v1").unwrap().clips.clear();
        project.nests.push(cut_core::Nest {
            id: "nest1".into(),
            name: Some("Interview".into()),
            tracks: vec![nested],
        });
    }
    let before = serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap();
    let reply = dispatch(&state, "media.remove", json!({"asset":"a1"}), test_actor()).await;
    let error = reply.error.expect("nested clips still use this asset");
    assert_eq!(error.code, error_codes::CONFLICT);
    assert!(
        error.cause.contains("2 clip")
            && error.cause.contains("nested-video")
            && error
                .cause
                .contains("inside the nested sequence 'Interview'")
    );
    assert!(error.suggested_action.unwrap().contains("media.remove"));
    assert_eq!(
        before,
        serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap()
    );
}

#[tokio::test]
async fn ripple_delete_reports_locked_track_and_signed_sync_offset() {
    let (_root, state) = locked_edit_fixture("a1t", false).await;
    for (verb, args) in [
        ("edit.add_track", json!({"kind":"audio","id":"a2t"})),
        (
            "edit.insert",
            json!({"asset":"a1","track":"a2t","at_ms":2000,"src_range_ms":[2000,4000],"ripple":false}),
        ),
        ("edit.track_lock", json!({"track":"a2t","on":true})),
    ] {
        let response = dispatch(&state, verb, args, test_actor()).await;
        assert!(response.ok, "fixture {verb}: {:?}", response.error);
    }
    let reply = dispatch(
        &state,
        "edit.ripple_delete",
        json!({"range_ms":[0,2000]}),
        test_actor(),
    )
    .await;
    assert!(reply.ok, "ripple should proceed: {:?}", reply.error);
    let result = reply.result.unwrap();
    assert_eq!(result["locked_tracks_unchanged"], json!(["a1t", "a2t"]));
    assert_eq!(
        result["out_of_sync"],
        json!([{"video_clip":"c2","audio_clip":"c4","offset_ms":-2000}])
    );
    assert_eq!(
        result["ripple_notice"],
        "Locked tracks stayed in place: A1, A2."
    );
    let project = dispatch(&state, "project.state", json!({}), test_actor()).await;
    assert_eq!(
        project.result.unwrap()["out_of_sync"],
        result["out_of_sync"]
    );
}

#[tokio::test]
async fn ripple_trim_leaves_the_locked_linked_partner_in_place() {
    let (_root, state) = locked_edit_fixture("a1t", false).await;
    for (verb, args) in [
        ("edit.add_track", json!({"kind":"audio","id":"a2t"})),
        (
            "edit.insert",
            json!({"asset":"a1","track":"a2t","at_ms":2000,"src_range_ms":[2000,4000],"ripple":false}),
        ),
        ("edit.track_lock", json!({"track":"a2t","on":true})),
    ] {
        let response = dispatch(&state, verb, args, test_actor()).await;
        assert!(response.ok, "fixture {verb}: {:?}", response.error);
    }

    let ordinary = dispatch(
        &state,
        "edit.trim",
        json!({"clip":"c2","src_in_ms":3000}),
        test_actor(),
    )
    .await;
    assert!(!ordinary.ok, "ordinary trim still honors the linked lock");

    let ripple = dispatch(
        &state,
        "edit.trim",
        json!({"clip":"c2","src_in_ms":3000,"ripple":true}),
        test_actor(),
    )
    .await;
    assert!(ripple.ok, "ripple trim should proceed: {:?}", ripple.error);
    let result = ripple.result.unwrap();
    assert_eq!(result["linked"], false);
    assert_eq!(result["locked_tracks_unchanged"], json!(["a1t", "a2t"]));
    assert_eq!(
        result["out_of_sync"],
        json!([{"video_clip":"c2","audio_clip":"c4","offset_ms":-1000}])
    );
}
