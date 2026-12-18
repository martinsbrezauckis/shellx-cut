//! A restore ("Restore this point", taking back a run) is ONE history step:
//! one Undo gives back exactly the state before it, one Redo restores again,
//! for every target `project.revert` accepts; internal rollbacks and older
//! revert records keep their own meaning.
use super::*;

fn actor() -> Actor {
    Actor::system()
}

fn tl(s: &ProjectStore) -> String {
    serde_json::to_string(&timeline_snapshot(&s.project).args).unwrap()
}

fn marker(s: &mut ProjectStore, n: u64) -> String {
    s.apply(
        "edit.add_marker",
        json!({"at_ms": n * 100, "label": format!("m{n}")}),
        actor(),
        None,
    )
    .unwrap()
    .op_id
}

fn history(s: &ProjectStore) -> (Vec<String>, usize) {
    (s.undo_history.clone(), s.undo_pos)
}

fn reopen(s: ProjectStore) -> ProjectStore {
    let dir = s.dir.clone();
    let live = (tl(&s), history(&s));
    drop(s);
    let reopened = ProjectStore::open(&dir).unwrap();
    assert_eq!(
        (tl(&reopened), history(&reopened)),
        live,
        "reopen replays the same state and history"
    );
    reopened
}

/// The installed Mac sequence: three edits, restore the first, Undo. Before
/// this change Undo went further back than the state before the restore.
#[test]
fn undo_after_restoring_the_first_of_three_edits_gives_all_three_back() {
    let d = tempfile::tempdir().unwrap();
    let mut s = ProjectStore::create(d.path(), "mac", None).unwrap();
    let first = marker(&mut s, 1);
    marker(&mut s, 2);
    marker(&mut s, 3);
    let before = tl(&s);
    s.revert(&first, actor()).unwrap();
    assert_eq!(s.project.markers.len(), 1);
    s.undo(actor()).unwrap();
    assert_eq!(
        tl(&s),
        before,
        "one Undo gives back the state before the restore"
    );
    s.redo(actor()).unwrap();
    assert_eq!(s.project.markers.len(), 1, "Redo restores again");
}

/// Every target kind `project.revert` accepted on candidate 7.
const KINDS: [&str; 8] = [
    "edit",
    "abandoned_line",
    "checkpoint",
    "autopilot",
    "recipe",
    "inside_group",
    "baseline",
    "already_undone",
];

/// One project per target kind, the target reference, and the timeline right
/// after the target (what candidate 7 restored too).
fn setup(kind: &str) -> (tempfile::TempDir, ProjectStore, String, String) {
    let d = tempfile::tempdir().unwrap();
    let mut s = ProjectStore::create(d.path(), kind, None).unwrap();
    let baseline = s.log.read_all().unwrap()[0].op_id.clone();
    let mut target_state = tl(&s);
    let target;
    marker(&mut s, 1);
    match kind {
        "edit" => {
            target = marker(&mut s, 2);
            target_state = tl(&s);
            marker(&mut s, 3);
        }
        "abandoned_line" => {
            target = marker(&mut s, 2);
            target_state = tl(&s);
            s.undo(actor()).unwrap();
            marker(&mut s, 3);
            assert!(
                !s.undo_history.contains(&target),
                "the target lies on an abandoned line"
            );
        }
        "checkpoint" | "autopilot" | "recipe" => {
            let name = match kind {
                "autopilot" => "autopilot-start",
                "recipe" => "recipe-demo-start",
                _ => "my point",
            };
            target_state = tl(&s);
            target = s.checkpoint(name, actor(), None).unwrap().0.id;
            marker(&mut s, 2);
            marker(&mut s, 3);
        }
        "inside_group" => {
            target = s
                .apply(
                    "edit.add_marker",
                    json!({"at_ms": 500, "label": "A", "group_id": "first-import-a9"}),
                    actor(),
                    None,
                )
                .unwrap()
                .op_id;
            target_state = tl(&s);
            s.apply(
                "edit.add_marker",
                json!({"at_ms": 600, "label": "B", "group_id": "first-import-a9"}),
                actor(),
                None,
            )
            .unwrap();
            assert!(
                !s.undo_history.contains(&target),
                "the target is inside a grouped step"
            );
            marker(&mut s, 3);
        }
        "baseline" => {
            target = baseline.clone();
            marker(&mut s, 2);
        }
        _ => {
            marker(&mut s, 2);
            target = marker(&mut s, 3);
            target_state = tl(&s);
            s.undo(actor()).unwrap();
            s.undo(actor()).unwrap();
        }
    }
    (d, s, target, target_state)
}

/// Prints the restored timeline of every target kind; the same test on the
/// base shows it unchanged.
#[test]
fn every_restore_target_restores_the_same_timeline() {
    for kind in KINDS {
        let (_d, mut s, target, target_state) = setup(kind);
        s.revert(&target, actor()).unwrap();
        eprintln!("RESTORED {kind} {}", tl(&s));
        assert_eq!(tl(&s), target_state, "{kind}");
    }
}

/// For every target kind: the restore is one pushed history step, Undo /
/// Redo / a new edit behave as for any edit, and every state survives close
/// and reopen.
#[test]
fn every_restore_target_is_one_history_step() {
    for kind in KINDS {
        let (_d, mut s, target, target_state) = setup(kind);
        let before = tl(&s);
        let (before_ids, before_pos) = history(&s);
        let log_len = s.log.read_all().unwrap().len();
        let ids = s.revert(&target, actor()).unwrap();
        assert_eq!(ids.len(), 1, "{kind}: one record");
        assert_eq!(s.log.read_all().unwrap().len(), log_len + 1, "{kind}");
        assert_eq!(
            tl(&s),
            target_state,
            "{kind}: the restored timeline is the state right after the target"
        );
        let record = s.log.read_all().unwrap().pop().unwrap();
        assert_eq!(
            record.rationale.as_deref(),
            Some("Restored an earlier point"),
            "{kind}"
        );
        // As before: the asked-for reference in the args, the resolved op in the detail.
        assert_eq!(
            record.args["to"],
            json!(target),
            "{kind}: the target stays in the record"
        );
        let resolved = crate::diff::resolve_ref(&s.project, &target).unwrap();
        assert_eq!(
            record.effects[0].detail["reverted_to"],
            json!(resolved),
            "{kind}"
        );
        let mut expected_ids = before_ids[..=before_pos].to_vec();
        expected_ids.push(ids[0].clone());
        assert_eq!(
            history(&s),
            (expected_ids.clone(), before_pos + 1),
            "{kind}: the restore is pushed, the redo side is cut"
        );
        let mut s = reopen(s);

        s.undo(actor()).unwrap();
        assert_eq!(
            tl(&s),
            before,
            "{kind}: one Undo gives back the state before the restore"
        );
        assert_eq!(s.undo_pos, before_pos, "{kind}");
        let mut s = reopen(s);
        s.redo(actor()).unwrap();
        assert_eq!(tl(&s), target_state, "{kind}: Redo restores again");
        let mut s = reopen(s);

        // A new edit after the restore is pushed after it; Undo of that edit
        // goes back to the restored state, the next Undo to the state before.
        marker(&mut s, 9);
        assert!(!s.redo_available(), "{kind}");
        s.undo(actor()).unwrap();
        assert_eq!(tl(&s), target_state, "{kind}");
        s.undo(actor()).unwrap();
        assert_eq!(tl(&s), before, "{kind}");
        // A new edit after Undo of the restore cuts the restore off the redo side.
        marker(&mut s, 8);
        assert!(!s.redo_available(), "{kind}");
        reopen(s);
    }
}

/// A rollback of a failed operation (Motion editable import) is no history
/// step: the history is as if the failed operation never happened.
#[test]
fn an_internal_rollback_leaves_the_history_as_before_the_failed_operation() {
    let d = tempfile::tempdir().unwrap();
    let mut s = ProjectStore::create(d.path(), "rollback", None).unwrap();
    marker(&mut s, 1);
    let before = tl(&s);
    let before_history = history(&s);
    let checkpoint = s.checkpoint("motion-import", actor(), None).unwrap().0.id;
    marker(&mut s, 2);
    marker(&mut s, 3);
    let ids = s.rollback_to(&checkpoint, actor()).unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(tl(&s), before);
    assert_eq!(
        history(&s),
        before_history,
        "the failed edits leave Undo and Redo"
    );
    assert!(!s.redo_available());
    let record = s.log.read_all().unwrap().pop().unwrap();
    assert_eq!(
        record.rationale.as_deref(),
        Some("Rolled back a failed change")
    );
    let mut s = reopen(s);
    s.undo(actor()).unwrap();
    assert!(
        s.project.markers.is_empty(),
        "Undo goes to the step before the failed operation"
    );
}

/// Projects written before this change keep the meaning of their revert
/// records: one with a `cursor` (target in the history) moves the cursor
/// there, one without (a checkpoint) leaves it.
#[test]
fn older_revert_records_replay_with_their_old_meaning() {
    for with_cursor in [true, false] {
        let d = tempfile::tempdir().unwrap();
        let mut s = ProjectStore::create(d.path(), "old", None).unwrap();
        let first = marker(&mut s, 1);
        let checkpoint = s.checkpoint("cp", actor(), None).unwrap().0.id;
        marker(&mut s, 2);
        marker(&mut s, 3);
        let tip = s.undo_history.len() - 1;
        // The record shape and live cursor rule of 0.6.122 and candidate 7.
        let mut extra = serde_json::Map::new();
        // The old revert resolved the reference first, as restore_point does.
        let target = if with_cursor {
            first.clone()
        } else {
            crate::diff::resolve_ref(&s.project, &checkpoint).unwrap()
        };
        extra.insert("reverted_to".into(), json!(target));
        if with_cursor {
            extra.insert("cursor".into(), json!(1));
        }
        s.set_timeline_as_of(
            &target,
            "project.revert",
            json!({"to": target}),
            Some(format!("revert to {target}")),
            actor(),
            extra,
        )
        .unwrap();
        let old_pos = if with_cursor { 1 } else { tip };
        s.undo_pos = old_pos;
        assert_eq!(s.project.markers.len(), 1);
        let mut s = reopen(s);
        assert_eq!(
            s.undo_pos, old_pos,
            "with_cursor={with_cursor}: the old position"
        );
        assert_eq!(
            s.undo_history.len(),
            tip + 1,
            "no step was pushed for an old record"
        );
        s.undo(actor()).unwrap();
        let expected = if with_cursor { 0 } else { 2 };
        assert_eq!(
            s.project.markers.len(),
            expected,
            "with_cursor={with_cursor}: Undo as before"
        );
    }
}

/// A restore to before a recording landing, or onto it: Undo of the restore
/// brings the whole recording back as the one step it was.
#[test]
fn undo_of_a_restore_brings_a_recording_landing_back_as_one_step() {
    let d = tempfile::tempdir().unwrap();
    let mut s = ProjectStore::create(d.path(), "landing", None).unwrap();
    let asset = |path: &str| Asset {
        full_file_digest: None,
        path: path.into(),
        hash: format!("sha256:{path}"),
        probe: Some(json!({"duration_ms": 3000})),
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    };
    s.record_import(None, asset("/cap/screen.mp4"), actor(), None)
        .unwrap();
    let before_recording = marker(&mut s, 1);
    let mut landing = RecordingLanding::new(&s.project);
    landing
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,3000],"ripple":false}),
        )
        .unwrap();
    landing
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"a1t","at_ms":0,"src_range_ms":[0,3000],"ripple":false}),
        )
        .unwrap();
    let recording = s
        .commit_recording_landing(landing, actor(), Some("Recording added".into()))
        .unwrap()
        .unwrap()
        .op_id;
    let landed = tl(&s);
    marker(&mut s, 2);
    let before = tl(&s);
    for target in [before_recording.clone(), recording.clone()] {
        s.revert(&target, actor()).unwrap();
        let clips = s
            .project
            .tracks
            .iter()
            .map(|t| t.clips.len())
            .sum::<usize>();
        assert_eq!(clips, if target == recording { 2 } else { 0 });
        s.undo(actor()).unwrap();
        assert_eq!(
            tl(&s),
            before,
            "Undo of the restore gives the recording back whole"
        );
    }
    s.undo(actor()).unwrap();
    assert_eq!(
        tl(&s),
        landed,
        "the recording is still one step in the history that follows"
    );
    s.undo(actor()).unwrap();
    assert!(s.project.tracks.iter().all(|t| t.clips.is_empty()));
    reopen(s);
}

#[test]
fn portable_first_undo_restores_the_packaged_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let mut source = ProjectStore::create(dir.path(), "source", None).unwrap();
    marker(&mut source, 1);
    let main = tl(&source);
    for alternate in [false, true] {
        if alternate {
            source
                .sequence_create("Review", false, actor(), None)
                .unwrap();
            marker(&mut source, 2);
        }
        let copy = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::create(copy.path(), "copy", None).unwrap();
        let package = store
            .record_portable_snapshot(source.project.clone(), "package.manifest.json", actor())
            .unwrap();
        assert_eq!(history(&store), (vec![package.op_id], 0));
        // A person opens the saved copy before editing. Also exercise the live
        // store when the snapshot replaced the default active sequence.
        let mut store = if alternate { store } else { reopen(store) };
        let baseline = tl(&source);
        marker(&mut store, 3);
        let edited = tl(&store);
        store.undo(actor()).unwrap();
        assert_eq!(tl(&store), baseline);
        assert!(!store.undo_available());

        let mut store = reopen(store);
        store.redo(actor()).unwrap();
        assert_eq!(tl(&store), edited);
        store.undo(actor()).unwrap();
        assert_eq!(tl(&store), baseline);
        if alternate {
            store.sequence_switch("seq1", actor(), None).unwrap();
            marker(&mut store, 4);
            let mut store = reopen(store);
            store.undo(actor()).unwrap();
            assert_eq!(tl(&store), main);
            assert!(!store.undo_available());
            store.sequence_switch("seq2", actor(), None).unwrap();
            store.redo(actor()).unwrap();
            assert_eq!(tl(&store), edited);
            reopen(store);
        }
    }
}
