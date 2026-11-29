//! Every exposed and internal live edit must have an explicit lock decision.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn schema() -> Value {
    serde_json::from_str(&std::fs::read_to_string(root().join("schema/verbs.json")).unwrap())
        .unwrap()
}

fn rows() -> Vec<Value> {
    std::fs::read_to_string(root().join("app/core/src/locked_track/classification.json"))
        .ok()
        .map(|s| serde_json::from_str(&s).unwrap())
        .unwrap_or_default()
}

pub(super) fn live_verbs() -> BTreeSet<String> {
    let source = include_str!("../store.rs");
    let body = source
        .split_once("pub fn apply_edit_verb_pinned(")
        .unwrap()
        .1
        .split_once("\n        other =>")
        .unwrap()
        .0;
    let mut names = BTreeSet::new();
    let mut pattern = String::new();
    for line in body.lines() {
        if pattern.is_empty() && !line.starts_with("        \"") {
            continue;
        }
        pattern.push_str(line.trim());
        if let Some((head, _)) = pattern.split_once("=>") {
            for (index, part) in head.split('"').enumerate() {
                if index % 2 == 1 {
                    assert!(part.contains('.'), "unrecognized live verb pattern: {head}");
                    assert!(names.insert(part.to_owned()), "duplicate live verb: {part}");
                }
            }
            pattern.clear();
        }
    }
    assert!(
        pattern.is_empty(),
        "unfinished live verb pattern: {pattern}"
    );
    names
}

#[test]
fn every_schema_verb_has_one_lock_classification() {
    let mut expected: BTreeSet<String> = schema()["verbs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap().to_owned())
        .collect();
    expected.extend(live_verbs());
    if let Ok(fake) = std::env::var("CUT_LOCK_TEST_FAKE_VERB") {
        expected.insert(fake);
    }
    let mut counts = BTreeMap::<String, usize>::new();
    for row in rows() {
        let name = row["verb"].as_str().expect("classification needs a verb");
        let class = row["class"].as_str().expect("classification needs a class");
        assert!(
            matches!(
                class,
                "GUARDED-BY-TARGET"
                    | "GUARDED-RIPPLE"
                    | "GUARDED-ELSEWHERE"
                    | "ALLOWED-ON-LOCKED"
                    | "NOT-A-TRACK-EDIT"
            ),
            "{name}: unknown class {class}"
        );
        assert!(
            row["detail"].as_str().is_some_and(|s| !s.trim().is_empty()),
            "{name}: missing target, check or reason"
        );
        if class == "GUARDED-ELSEWHERE" {
            let reference = row["detail"].as_str().unwrap().split(';').next().unwrap();
            let (path, line) = reference
                .rsplit_once(':')
                .unwrap_or_else(|| panic!("{name}: expected file:line"));
            let line: usize = line
                .parse()
                .unwrap_or_else(|_| panic!("{name}: invalid check line"));
            let source = std::fs::read_to_string(root().join(path))
                .unwrap_or_else(|_| panic!("{name}: missing check file {path}"));
            assert!(
                line > 0 && source.lines().nth(line - 1).is_some(),
                "{name}: check line does not exist: {reference}"
            );
        }
        assert!(
            expected.contains(name),
            "{name}: classification has no schema or live verb"
        );
        *counts.entry(name.to_owned()).or_default() += 1;
    }
    for name in expected {
        assert_eq!(
            counts.get(&name).copied().unwrap_or(0),
            1,
            "{name} must have exactly one locked-track classification"
        );
    }
}

#[test]
fn guarded_server_routes_have_registered_fixtures() {
    let path = root().join("app/server/src/dispatch/tests/locked_track_cases.rs");
    let source = std::fs::read_to_string(path).expect("executable server cases");
    let mut registered = BTreeMap::<String, usize>::new();
    for line in source.lines().map(str::trim) {
        let rest = line
            .strip_prefix("case ")
            .or_else(|| line.strip_prefix("unix "))
            .or_else(|| line.strip_prefix("owner "));
        let Some(rest) = rest else { continue };
        let name = rest
            .strip_prefix('"')
            .and_then(|s| s.split_once('"'))
            .map(|(name, _)| name)
            .expect("case name");
        *registered.entry(name.to_owned()).or_default() += 1;
    }
    let mut guarded: Vec<String> = rows()
        .iter()
        .filter(|row| row["class"] == "GUARDED-ELSEWHERE")
        .map(|row| row["verb"].as_str().unwrap().to_owned())
        .collect();
    if let Ok(fake) = std::env::var("CUT_LOCK_TEST_FAKE_SERVER_VERB") {
        guarded.push(fake);
    }
    for name in guarded {
        assert_eq!(
            registered.get(&name),
            Some(&1),
            "{name}: guarded server route has no registered executable case"
        );
    }
}

#[test]
fn allowed_verbs_are_explicitly_pinned_with_reasons() {
    let expected: BTreeMap<&str, &str> = [
        ("audio.dub", "Dubbing adds a fresh track without changing existing locked tracks."),
        ("edit.add_marker", "Project markers do not alter a track or its clips."),
        ("edit.add_track", "Adding an empty track does not change any existing track."),
        ("edit.blend", "The track blend control can be adjusted while its clips stay protected."),
        ("edit.mark_scenes", "Scene markers help navigate the project without changing clips."),
        ("edit.move_marker", "Project markers do not alter a track or its clips."),
        ("edit.mute", "The track mix control can be adjusted while its clips stay protected."),
        ("edit.pan", "The track mix control can be adjusted while its clips stay protected."),
        ("edit.remove_marker", "Project markers do not alter a track or its clips."),
        ("edit.reorder_track", "Reordering tracks changes their stacking order without changing their clips."),
        ("edit.restore", "History navigation restores an earlier project state, including locked tracks."),
        ("edit.solo", "The track mix control can be adjusted while its clips stay protected."),
        ("edit.track_lock", "A locked track must remain unlockable."),
        ("edit.track_visible", "The track visibility control can be changed without altering clips."),
        ("edit.update_marker", "Project markers do not alter a track or its clips."),
        ("media.relink", "Replacing or relinking footage is an action on the media bin and reaches every use of that media; a track lock protects the placement and the properties of the clips on that track."),
        ("media.remove", "Unused media may be removed while tracks are locked; media used by any live clip cannot be removed."),
        ("project.group_reject", "Rejecting a recent compound action restores the previous history state."),
        ("project.redo", "History navigation restores an earlier project state, including locked tracks."),
        ("project.revert", "History navigation restores an earlier project state, including locked tracks."),
        ("project.sequence_delete", "Deleting a whole sequence from the project is a bin action, as in the large editors."),
        ("project.undo", "History navigation restores an earlier project state, including locked tracks."),
    ].into_iter().collect();
    let actual: BTreeMap<String, String> = rows()
        .into_iter()
        .filter(|row| row["class"] == "ALLOWED-ON-LOCKED")
        .map(|row| {
            (
                row["verb"].as_str().unwrap().to_owned(),
                row["detail"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        actual,
        expected
            .into_iter()
            .map(|(name, reason)| (name.to_owned(), reason.to_owned()))
            .collect()
    );
}
