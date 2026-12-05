//! The sentence a person reads when a project is refused at open.

use cut_core::{
    timeline_snapshot, Actor, ActorKind, Asset, Clip, OpEffect, OpRecord, OpStatus, ProjectStore,
};
use serde_json::{json, Value};

fn actor() -> Actor {
    Actor {
        kind: ActorKind::Agent,
        name: "own-shape".into(),
        via: "test".into(),
        request: None,
    }
}

fn asset(name: &str) -> Asset {
    Asset {
        full_file_digest: None,
        path: format!("/testdata/{name}.mp4"),
        hash: format!(
            "sha256:{}",
            name.repeat(16).chars().take(64).collect::<String>()
        ),
        probe: Some(json!({"duration_ms": 10_000})),
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    }
}

fn build_project(dir: &std::path::Path) -> ProjectStore {
    let mut store = ProjectStore::create(dir, "demo", None).unwrap();
    store
        .record_import(None, asset("main"), actor(), None)
        .unwrap();
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,4000]}),
            actor(),
            None,
        )
        .unwrap();
    store
}

fn write_project(records: &[OpRecord]) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for sub in ["receipts", "proxies", "filmstrip"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let body = records
        .iter()
        .map(|record| format!("{}\n", serde_json::to_string(record).unwrap()))
        .collect::<String>();
    std::fs::write(dir.join("ops.jsonl"), body).unwrap();
    temp
}

fn revert_record(store: &ProjectStore, snapshot: Value) -> OpRecord {
    let mut detail = serde_json::Map::new();
    detail.insert("restored_timeline".into(), snapshot);
    detail.insert("reverted_to".into(), json!("op_000001"));
    OpRecord {
        op_id: store.log.next_id().unwrap(),
        ts: "2026-11-30T00:00:00.000Z".into(),
        actor: actor(),
        verb: "project.revert".into(),
        args: json!({"to": "op_000001"}),
        rationale: None,
        effects: vec![OpEffect {
            track: None,
            detail,
        }],
        inverse: None,
        status: OpStatus::Applied,
    }
}

/// The journal of `store` plus one restore record holding `snapshot`.
fn journal_with(store: &ProjectStore, snapshot: Value) -> Vec<OpRecord> {
    let mut records = store.log.read_all().unwrap();
    records.push(revert_record(store, snapshot));
    records
}

/// What a person reads when a project is refused at open: the engine's
/// message names the history file and the saved step, and the action says
/// what to do. (The Projects panel shows only the message and the action.)
#[test]
fn refused_open_names_the_file_and_the_step_and_says_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let mut project = store.project.clone();
    if let Clip::Media(clip) = &mut project.track_mut("v1").unwrap().clips[0] {
        clip.nest = Some("nest_missing".into());
        clip.asset = "nest_missing".into();
    }
    let records = journal_with(&store, timeline_snapshot(&project).args);
    let bad_step = records.last().unwrap().op_id.clone();
    let crafted = write_project(&records);
    let Err(error) = ProjectStore::open(crafted.path()) else {
        panic!("a clip naming a missing nest must refuse the open");
    };
    assert_eq!(error.code, "invalid_args");
    let file = crafted.path().join("ops.jsonl");
    assert!(
        error.message.contains(&file.display().to_string()),
        "message must name the file: {}",
        error.message
    );
    assert!(error.message.contains(&bad_step), "{}", error.message);
    assert!(error.message.contains("nest_missing"), "{}", error.message);
    assert!(error.message.starts_with("This project cannot be opened"));
    let action = error.suggested_action.expect("an action for the person");
    assert!(action.contains("backup"), "{action}");
    // No engine verb name in the interface text.
    for text in [error.message.as_str(), action.as_str()] {
        assert!(!text.contains("project.revert"), "{text}");
    }
}
