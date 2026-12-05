//! A person's OWN project, written by an earlier build, must still open.
//!
//! Each shape below is one that a published build could really write (the
//! writer is named per test). The restore-snapshot validator must accept it on
//! live undo/redo and on replay of the journal, while the hostile shapes next
//! to it (an unsafe asset id, a missing nest, a repeated media clip id) stay
//! refused.

use cut_core::{
    rebuild_from_log, timeline_snapshot, Actor, ActorKind, Asset, CaptionClip, Clip, ClipMatte,
    MatteBg, MatteMode, MatteModel, MatteQuality, OpEffect, OpRecord, OpStatus, ProjectStore,
    Track, TrackKind,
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

fn assert_opens(store: &ProjectStore, snapshot: Value, what: &str) {
    let records = journal_with(store, snapshot);
    rebuild_from_log(&records).unwrap_or_else(|e| panic!("{what}: rebuild refused: {}", e.cause));
    let dir = write_project(&records);
    if let Err(e) = ProjectStore::open(dir.path()) {
        panic!("{what}: open refused: {} / {}", e.message, e.cause);
    }
}

fn assert_refused(store: &ProjectStore, snapshot: Value, expect: &str) {
    let records = journal_with(store, snapshot);
    let error = rebuild_from_log(&records).expect_err("hostile shape must be refused");
    assert_eq!(error.code, "invalid_args", "{error}");
    assert!(
        error.cause.contains(expect) || error.message.contains(expect),
        "refusal '{}' should name '{expect}'",
        error.cause
    );
    let dir = write_project(&records);
    assert!(ProjectStore::open(dir.path()).is_err());
}

fn caption_track(template: &Track, id: &str, clip_ids: &[&str], style: Option<&str>) -> Track {
    Track {
        id: id.into(),
        kind: TrackKind::Caption,
        clips: clip_ids
            .iter()
            .enumerate()
            .map(|(i, clip_id)| {
                Clip::Caption(CaptionClip {
                    id: (*clip_id).into(),
                    text: "hello".into(),
                    style_ref: style.map(str::to_string),
                    range_ms: [i as u64 * 1000, i as u64 * 1000 + 900],
                })
            })
            .collect(),
        ..template.clone()
    }
}

/// Writer: `media.remove` only counted live clips (store.rs
/// `record_remove_asset`), so undoing the delete of the last clip that used
/// the asset restored a clip whose asset had been removed since.
#[test]
fn live_undo_after_removing_the_unused_asset_still_works_and_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = build_project(dir.path());
    store
        .apply(
            "edit.ripple_delete",
            json!({"range_ms":[0,4000]}),
            actor(),
            None,
        )
        .unwrap();
    store.record_remove_asset("a1", actor(), None).unwrap();
    store
        .undo(actor())
        .unwrap_or_else(|e| panic!("undo refused: {} / {}", e.message, e.cause));
    store.redo(actor()).unwrap();
    store.undo(actor()).unwrap();
    let project_dir = store.dir.clone();
    drop(store);
    let reopened = ProjectStore::open(&project_dir)
        .unwrap_or_else(|e| panic!("reopen refused: {} / {}", e.message, e.cause));
    assert!(reopened.project.assets.is_empty());
}

#[test]
fn clip_and_matte_background_of_a_removed_asset_open() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let mut project = store.project.clone();
    if let Clip::Media(clip) = &mut project.track_mut("v1").unwrap().clips[0] {
        clip.asset = "a_removed".into();
        clip.matte = Some(ClipMatte {
            mode: MatteMode::Replace,
            model: MatteModel::Rvm,
            bg: Some(MatteBg::Asset {
                asset: "a_removed_bg".into(),
            }),
            quality: MatteQuality::Good,
            seed: None,
        });
    }
    assert_opens(
        &store,
        timeline_snapshot(&project).args,
        "clip and matte of removed assets",
    );
}

/// Writer: recordings (`take_link`) and transcript ignores kept the asset id
/// after `media.remove` in every build before the metadata-use check.
#[test]
fn recording_take_and_transcript_ignore_of_a_removed_asset_open() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let mut project = store.project.clone();
    project.recordings.push(
        serde_json::from_value(json!({
            "id": "take-1",
            "capture_folder": "/cap",
            "source": "screen.mp4",
            "events": "events.json",
            "pending_plan": "plan.json",
            "applied_plan": "plan.json",
            "clip_ids": ["c_deleted"],
            "asset": "a_removed_screen",
            "camera_asset": "a_removed_camera",
            "segments": []
        }))
        .unwrap(),
    );
    project.transcript_ignores.push(cut_core::TranscriptIgnore {
        asset: "a_removed_speech".into(),
        word_range: [0, 3],
    });
    assert_opens(
        &store,
        timeline_snapshot(&project).args,
        "take and ignore of removed assets",
    );
}

/// Writer: `edit.replace` on a nest clip sets `asset` and leaves `nest`.
#[test]
fn nest_clip_whose_asset_was_replaced_opens() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = build_project(dir.path());
    store
        .record_import(None, asset("other"), actor(), None)
        .unwrap();
    store
        .apply(
            "edit.nest",
            json!({"clips":["c1"],"name":"Nested"}),
            actor(),
            None,
        )
        .unwrap();
    let mut project = store.project.clone();
    if let Clip::Media(clip) = &mut project.track_mut("v1").unwrap().clips[0] {
        assert!(clip.nest.is_some());
        clip.asset = "a2".into();
    }
    assert_opens(&store, timeline_snapshot(&project).args, "replaced nest");
}

/// Writer: `captions.translate` with mode=track names every clip
/// `xl_<lang>_NNNN` and does not de-duplicate against an earlier run, so two
/// translations into one language gave two caption tracks with equal clip ids.
#[test]
fn caption_clip_ids_repeated_on_two_caption_tracks_open() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let mut project = store.project.clone();
    let template = project.tracks[0].clone();
    project.tracks.push(caption_track(
        &template,
        "cap_de",
        &["xl_de_0001", "xl_de_0002"],
        None,
    ));
    project.tracks.push(caption_track(
        &template,
        "cap_de_2",
        &["xl_de_0001", "xl_de_0002"],
        None,
    ));
    assert_opens(&store, timeline_snapshot(&project).args, "translated twice");
}

/// Writer: `captions.set_text{style_ref:""}` (core `caption_set_text`) stores
/// the empty string as given.
#[test]
fn caption_with_an_empty_style_reference_opens() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let mut project = store.project.clone();
    let template = project.tracks[0].clone();
    project
        .tracks
        .push(caption_track(&template, "cap1", &["s1"], Some("")));
    assert_opens(&store, timeline_snapshot(&project).args, "empty style_ref");
}

/// Writer: `captions.add_text` finds its track by the id `txt1` without
/// checking its kind, and `edit.add_track` lets a person name a video track
/// `txt1`: the caption clip then sits on that video track.
#[test]
fn caption_clip_on_a_video_track_named_txt1_opens() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let mut project = store.project.clone();
    let template = project.tracks[0].clone();
    let mut track = caption_track(&template, "txt1", &["s1"], None);
    track.kind = TrackKind::Video;
    project.tracks.push(track);
    assert_opens(&store, timeline_snapshot(&project).args, "caption on video");
}

/// Writer: `captions.set_style{ref:""}` stores the style under the empty name.
#[test]
fn caption_style_saved_under_an_empty_name_opens() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let mut project = store.project.clone();
    let style = serde_json::from_value(json!({"font":"Inter","size":42,"color":"#fff"})).unwrap();
    project.caption_styles.insert(String::new(), style);
    assert_opens(&store, timeline_snapshot(&project).args, "empty style name");
}

#[test]
fn hostile_shapes_stay_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = build_project(dir.path());

    // An asset id that is not one safe name (a path) is never accepted, even
    // though a merely missing asset is.
    let mut project = store.project.clone();
    if let Clip::Media(clip) = &mut project.track_mut("v1").unwrap().clips[0] {
        clip.asset = "../../etc/passwd".into();
    }
    assert_refused(&store, timeline_snapshot(&project).args, "../../etc/passwd");

    let mut project = store.project.clone();
    if let Clip::Media(clip) = &mut project.track_mut("v1").unwrap().clips[0] {
        clip.matte = Some(ClipMatte {
            mode: MatteMode::Replace,
            model: MatteModel::Rvm,
            bg: Some(MatteBg::Asset {
                asset: "../bg".into(),
            }),
            quality: MatteQuality::Good,
            seed: None,
        });
    }
    assert_refused(&store, timeline_snapshot(&project).args, "../bg");

    // A repeated MEDIA clip id.
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"v1","at_ms":4000,"src_range_ms":[0,1000]}),
            actor(),
            None,
        )
        .unwrap();
    let mut project = store.project.clone();
    let first = match &project.track("v1").unwrap().clips[0] {
        Clip::Media(c) => c.id.clone(),
        _ => panic!("media"),
    };
    if let Clip::Media(second) = &mut project.track_mut("v1").unwrap().clips[1] {
        second.id = first.clone();
    }
    assert_refused(&store, timeline_snapshot(&project).args, &first);

    // A clip naming a nest the snapshot does not hold.
    let mut project = store.project.clone();
    if let Clip::Media(clip) = &mut project.track_mut("v1").unwrap().clips[0] {
        clip.nest = Some("nest_missing".into());
        clip.asset = "nest_missing".into();
    }
    assert_refused(&store, timeline_snapshot(&project).args, "nest_missing");
}
