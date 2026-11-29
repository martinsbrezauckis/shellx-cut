//! Synthetic regression journal shaped like an interrupted-recording recovery.
//! All identities and probe metadata are fictional. No media bytes or probe
//! receipts are needed: opening replays the journal itself.
use cut_core::{rebuild_from_log, Actor, OpRecord, ProjectStore};
use serde_json::{json, Value};

fn media<'a>(project: &'a cut_core::Project, id: &str) -> &'a cut_core::MediaClip {
    let (track, index) = project.find_clip(id).unwrap();
    match &project.track(track).unwrap().clips[index] {
        cut_core::Clip::Media(clip) => clip,
        _ => panic!("expected media"),
    }
}

const JOURNAL: &str = include_str!("recovered_reopen_ops.jsonl");

fn records() -> Vec<OpRecord> {
    JOURNAL
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn recovered_reopen_evidence_journal_preserves_timeline_and_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("recovered.cutproj");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("ops.jsonl"), JOURNAL).unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("recovered_reopen_tracks.json")).unwrap();
    let replayed =
        rebuild_from_log(&records()).expect("evidence journal must replay without probes");
    assert_eq!(serde_json::to_value(&replayed.tracks).unwrap(), expected);
    let opened = ProjectStore::open(&dir).expect("saved recovered project must reopen");
    assert_eq!(opened.project.tracks, replayed.tracks);
    assert_eq!(
        std::fs::read_to_string(dir.join("ops.jsonl")).unwrap(),
        JOURNAL
    );
    drop(opened);
    assert_eq!(
        ProjectStore::open(&dir).unwrap().project.tracks,
        replayed.tracks
    );
}

#[test]
fn recovered_reopen_legacy_insert_with_markers_is_one_undo_step() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("recovered.cutproj");
    std::fs::create_dir(&dir).unwrap();
    // Through the video+markers insert, before the separate recovered sound.
    let prefix = JOURNAL.lines().take(9).collect::<Vec<_>>().join("\n") + "\n";
    std::fs::write(dir.join("ops.jsonl"), &prefix).unwrap();
    let mut opened = ProjectStore::open(&dir).expect("legacy recovered insert must reopen");
    let before = opened.project.tracks.clone();
    assert_eq!(media(&opened.project, "c3").markers.len(), 1);
    opened.undo(Actor::system()).unwrap();
    assert!(opened.project.find_clip("c3").is_none());
    assert!(opened.project.find_clip("c1").is_some());
    drop(opened);
    let mut opened = ProjectStore::open(&dir).unwrap();
    opened.redo(Actor::system()).unwrap();
    assert_eq!(opened.project.tracks, before);
    assert!(std::fs::read_to_string(dir.join("ops.jsonl"))
        .unwrap()
        .starts_with(&prefix));
}

#[test]
fn recovered_reopen_plain_insert_uses_own_effect_and_live_rule_is_unchanged() {
    let mut ops = records();
    // Marker-free recovery uses the ordinary (not lowered) replay branch.
    ops[8]
        .effects
        .retain(|effect| effect.detail.get("added_clip").is_some());
    let project = rebuild_from_log(&ops).expect("plain recovery insert must replay");
    assert_eq!(media(&project, "c3").src_out_ms, 30_033);
    let mut before = rebuild_from_log(&ops[..8]).unwrap();
    let error = cut_core::edit::insert(&mut before, "a3", "v1", 30_200, None, false).unwrap_err();
    assert_eq!(
        error.message,
        "asset 'a3' has no probe yet — full-length insert needs a duration"
    );
    assert_eq!(
        error.cause,
        "src_range_ms was omitted and probe.duration_ms is unavailable"
    );
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("run media.probe first or pass src_range_ms")
    );
}

#[test]
fn recovered_reopen_explicit_args_win_and_missing_effect_keeps_probe_fallback() {
    let mut ops = records();
    ops.truncate(9);
    ops[8]
        .effects
        .retain(|effect| effect.detail.get("added_clip").is_some());
    ops[8].args["src_range_ms"] = json!([0, 100]);
    assert_eq!(
        media(&rebuild_from_log(&ops).unwrap(), "c3").src_out_ms,
        100
    );
    ops[8].args.as_object_mut().unwrap().remove("src_range_ms");
    ops[8].effects[0].detail.remove("src_range_ms");
    assert!(rebuild_from_log(&ops)
        .unwrap_err()
        .message
        .contains("has no probe yet"));
    ops[7].effects[0].detail["asset"]["probe"] = json!({"duration_ms": 30033});
    assert_eq!(
        media(&rebuild_from_log(&ops).unwrap(), "c3").src_out_ms,
        30033
    );
}

#[test]
fn recovered_reopen_rejects_invalid_effect_ranges_and_known_duration_overrun() {
    for range in [
        json!([0]),
        json!([0, 1, 2]),
        json!([-1, 30033]),
        json!([0, "30033"]),
        json!(null),
    ] {
        let mut ops = records();
        ops.truncate(9);
        ops[8].effects[0]
            .detail
            .insert("src_range_ms".into(), range);
        assert!(rebuild_from_log(&ops)
            .unwrap_err()
            .cause
            .contains("malformed"));
    }
    for range in [json!([100, 100]), json!([101, 100]), json!([0, 30034])] {
        let mut ops = records();
        ops.truncate(9);
        ops[7].effects[0].detail["asset"]["probe"] = json!({"duration_ms":30033});
        ops[8].effects[0]
            .detail
            .insert("src_range_ms".into(), range);
        assert!(rebuild_from_log(&ops).is_err());
    }
}

#[test]
fn recovered_reopen_never_borrows_another_clip_or_track_range() {
    for field in ["added_clip", "track"] {
        let mut ops = records();
        ops.truncate(9);
        ops[8].effects[0]
            .detail
            .insert(field.into(), json!("unrelated"));
        // `track` is a flattened OpEffect field, not part of its detail map.
        if field == "track" {
            ops[8].effects[0].detail.remove("track");
            ops[8].effects[0].track = Some("unrelated".into());
        }
        // The added_clip pins itself; use an unrelated effect without a range
        // first so the insert's actual allocation cannot borrow the later one.
        if field == "added_clip" {
            let mut unrelated = ops[8].effects[0].clone();
            unrelated.detail.insert("added_clip".into(), json!("c3"));
            unrelated.detail.remove("src_range_ms");
            ops[8].effects.insert(0, unrelated);
        }
        assert!(rebuild_from_log(&ops)
            .unwrap_err()
            .message
            .contains("has no probe yet"));
    }
}

#[test]
fn recovered_reopen_multiple_lowered_inserts_match_ranges_by_recorded_clip() {
    let mut ops = records();
    let sound_import = ops.remove(9);
    let add_track = ops.remove(9);
    let sound_insert = ops.remove(9);
    ops.insert(8, sound_import);
    ops.insert(9, add_track);
    let insert = &mut ops[10];
    // Both clips on v1 ensures matching is by pinned ID, not simply by track.
    let mut sound_effect = sound_insert.effects[0].clone();
    sound_effect.track = Some("v1".into());
    insert.effects.insert(1, sound_effect);
    let lower = insert
        .effects
        .iter_mut()
        .find(|fx| fx.detail.contains_key("lowered"))
        .unwrap();
    let mut args = sound_insert.args;
    args["track"] = json!("v1");
    args.as_object_mut().unwrap().remove("src_range_ms");
    lower
        .detail
        .get_mut("lowered")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push(json!({"verb":"edit.insert","args":args}));
    let project = rebuild_from_log(&ops).unwrap();
    assert_eq!(media(&project, "c3").src_out_ms, 30033);
    assert_eq!(media(&project, "c4").src_in_ms, 30033);
    assert_eq!(media(&project, "c4").src_out_ms, 31658);
}

#[test]
fn recovered_reopen_malformed_insert_arguments_are_refused_without_panicking() {
    for args in [json!(null), json!([]), json!("broken"), json!(123)] {
        let mut ops = records();
        ops.truncate(9);
        ops[8]
            .effects
            .retain(|fx| fx.detail.contains_key("added_clip"));
        ops[8].effects[0].track = None;
        ops[8].args = args;
        assert!(rebuild_from_log(&ops).is_err());
    }
}

#[test]
fn recovered_reopen_unprobed_effect_range_cannot_overflow_timeline() {
    let mut ops = records();
    ops.truncate(9);
    ops[8].effects[0]
        .detail
        .insert("src_range_ms".into(), json!([0, u64::MAX]));
    let error = rebuild_from_log(&ops).unwrap_err();
    assert!(error.cause.contains("overflows the timeline"));
}
