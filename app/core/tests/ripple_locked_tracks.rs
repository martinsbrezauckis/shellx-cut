use cut_core::{rebuild_from_log, Actor, Asset, OpRecord, ProjectStore};
use serde_json::{json, Value};

fn edit(store: &mut ProjectStore, verb: &str, args: Value) -> OpRecord {
    store
        .apply(verb, args, Actor::system(), None)
        .unwrap_or_else(|error| panic!("{verb} should succeed: {}", error.message))
}

fn fixture(dir: &std::path::Path) -> ProjectStore {
    let mut store = ProjectStore::create(dir, "ripple-test", None).unwrap();
    for asset in ["talk", "music"] {
        store
            .record_import(
                Some(asset.into()),
                Asset {
                    path: format!("/fixture/{asset}.mp4"),
                    hash: format!("sha256:{asset}"),
                    full_file_digest: None,
                    probe: Some(json!({"duration_ms":8000})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
    }
    edit(
        &mut store,
        "edit.add_track",
        json!({"kind":"audio","id":"a2t"}),
    );
    for args in [
        json!({"track":"v1","asset":"talk","at_ms":0,"src_range_ms":[0,2000]}),
        json!({"track":"v1","asset":"talk","at_ms":2000,"src_range_ms":[2000,6000]}),
        json!({"track":"a1t","asset":"talk","at_ms":2000,"src_range_ms":[2000,6000]}),
        json!({"track":"a2t","asset":"music","at_ms":0,"src_range_ms":[0,8000]}),
    ] {
        edit(&mut store, "edit.insert", args);
    }
    for track in ["a1t", "a2t"] {
        edit(
            &mut store,
            "edit.track_lock",
            json!({"track":track,"on":true}),
        );
    }
    store
}

#[test]
fn ripple_skips_locked_tracks_and_reports_the_linked_offset() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = fixture(dir.path());
    let before = store.project.clone();
    let ripple = edit(
        &mut store,
        "edit.ripple_delete",
        json!({"range_ms":[0,2000]}),
    );
    for track in ["a1t", "a2t"] {
        assert_eq!(
            serde_json::to_vec(store.project.track(track).unwrap()).unwrap(),
            serde_json::to_vec(before.track(track).unwrap()).unwrap()
        );
    }
    assert_eq!(store.project.track("v1").unwrap().duration_ms(), 4000);
    assert_eq!(
        cut_core::asset_references::references(&store.project, "talk").len(),
        2
    );
    let note = ripple
        .effects
        .iter()
        .find(|effect| effect.detail.contains_key("locked_tracks_unchanged"))
        .expect("ripple should report the locked tracks and offset");
    assert_eq!(
        note.detail["locked_tracks_unchanged"],
        json!(["a1t", "a2t"])
    );
    assert_eq!(
        note.detail["out_of_sync"],
        json!([{"video_clip":"c2","audio_clip":"c3","offset_ms":-2000}])
    );
    let after = serde_json::to_vec(&store.project).unwrap();
    store.undo(Actor::system()).unwrap();
    assert_eq!(
        serde_json::to_vec(&store.project).unwrap(),
        serde_json::to_vec(&before).unwrap()
    );
    store.redo(Actor::system()).unwrap();
    assert_eq!(serde_json::to_vec(&store.project).unwrap(), after);
    let reopened = ProjectStore::open(&store.dir).unwrap();
    assert_eq!(serde_json::to_vec(&reopened.project).unwrap(), after);

    edit(
        &mut store,
        "edit.track_lock",
        json!({"track":"a1t","on":false}),
    );
    edit(
        &mut store,
        "edit.move",
        json!({"clip":"c3","to_track":"a1t","at_ms":0,"placement":"overwrite","ripple":false}),
    );
    assert!(cut_core::ripple_sync::out_of_sync(&store.project).is_empty());
    assert_eq!(
        store.project,
        rebuild_from_log(&store.log.read_all().unwrap()).unwrap()
    );
}

#[test]
fn recorded_ripple_ignores_changed_locks_during_replay() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = fixture(dir.path());
    let lock_revision = store.log.read_all().unwrap().len();
    let ripple = edit(
        &mut store,
        "edit.ripple_delete",
        json!({"range_ms":[0,2000]}),
    );
    let mut replayed = rebuild_from_log(&store.log.read_all().unwrap()[..lock_revision]).unwrap();
    replayed.track_mut("v1").unwrap().locked = true;
    replayed.track_mut("a1t").unwrap().locked = false;
    replayed.track_mut("a2t").unwrap().locked = false;
    cut_core::store::apply_record(&mut replayed, &ripple, &[]).unwrap();
    for track in ["v1", "a1t", "a2t"] {
        assert_eq!(
            replayed.track(track).unwrap().clips,
            store.project.track(track).unwrap().clips
        );
    }
}

#[test]
fn saved_history_without_ripple_policy_keeps_its_historical_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.cutproj");
    std::fs::create_dir(&path).unwrap();
    let journal = include_str!("recovered_reopen_ops.jsonl");
    std::fs::write(path.join("ops.jsonl"), journal).unwrap();
    let store = ProjectStore::open(&path).unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("recovered_reopen_tracks.json")).unwrap();
    assert_eq!(
        serde_json::to_vec(&store.project.tracks).unwrap(),
        serde_json::to_vec(&serde_json::from_value::<Vec<cut_core::Track>>(expected).unwrap())
            .unwrap()
    );
    assert_eq!(
        std::fs::read(path.join("ops.jsonl")).unwrap(),
        journal.as_bytes()
    );
}
