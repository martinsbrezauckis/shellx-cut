//! Received-journal restore snapshot validation tests.
//!
//! Every test builds a real project with valid assets, writes a crafted record
//! into `ops.jsonl` (or `.history-snapshots`), and asserts that `ProjectStore::open`,
//! `rebuild_from_log`, and `apply_record` refuse the malformed snapshot whole
//! without partial mutation.

use cut_core::{
    apply_edit_verb, apply_record, rebuild_from_log, timeline_snapshot, Actor, ActorKind,
    Adjustment, Asset, CaptionClip, Clip, ClipMatte, GapClip, InverseOp, Marker, MatteBg,
    MatteMode, MatteModel, MatteQuality, MediaClip, Nest, OpEffect, OpRecord, OpStatus,
    ProjectStore, Track, TrackKind, TranscriptIgnore,
};
use serde_json::{json, Value};

fn actor() -> Actor {
    Actor {
        kind: ActorKind::Agent,
        name: "sec-test".into(),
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

fn write_crafted_project(records: &[OpRecord]) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    std::fs::create_dir_all(dir.join("receipts")).unwrap();
    std::fs::create_dir_all(dir.join("proxies")).unwrap();
    std::fs::create_dir_all(dir.join("filmstrip")).unwrap();
    let body = records
        .iter()
        .map(|record| format!("{}\n", serde_json::to_string(record).unwrap()))
        .collect::<String>();
    std::fs::write(dir.join("ops.jsonl"), body).unwrap();
    temp
}

fn restore_record(op_id: String, verb: &str, detail_key: &str, snapshot: Value) -> OpRecord {
    let mut detail = serde_json::Map::new();
    detail.insert(detail_key.into(), snapshot);
    if verb == "project.revert" {
        detail.insert("reverted_to".into(), json!("op_000001"));
    }
    OpRecord {
        op_id,
        ts: "2026-11-30T00:00:00.000Z".into(),
        actor: actor(),
        verb: verb.into(),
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

fn assert_refused_whole(store: &ProjectStore, snapshot: Value, expected_substr: &str) {
    let before = store.project.clone();
    let prior = store.log.read_all().unwrap();
    let next_id = store.log.next_id().unwrap();

    for (verb, key) in [
        ("edit.restore", "restored_timeline"),
        ("edit.restore", "rebase_new_timeline"),
        ("project.revert", "restored_timeline"),
        ("project.undo", "restored_timeline"),
        ("project.redo", "restored_timeline"),
    ] {
        let record = restore_record(next_id.clone(), verb, key, snapshot.clone());
        let mut candidate = before.clone();
        let err = apply_record(&mut candidate, &record, &prior)
            .expect_err(&format!("{verb}/{key} must refuse invalid snapshot"));
        assert_eq!(err.code, "invalid_args", "{verb}/{key}: {err}");
        assert!(
            err.cause.contains(expected_substr) || err.message.contains(expected_substr),
            "{verb}/{key} error '{err}' did not name '{expected_substr}'"
        );
        assert_eq!(
            candidate, before,
            "{verb}/{key} must refuse whole without partial mutation"
        );
    }

    let mut candidate = before.clone();
    let err = apply_edit_verb(&mut candidate, "edit._set_timeline", &snapshot)
        .expect_err("edit._set_timeline must refuse invalid snapshot");
    assert_eq!(err.code, "invalid_args", "{err}");
    assert_eq!(candidate, before);

    let mut open_records = prior.clone();
    open_records.push(restore_record(
        next_id,
        "project.revert",
        "restored_timeline",
        snapshot,
    ));
    let crafted = write_crafted_project(&open_records);
    let Err(err) = ProjectStore::open(crafted.path()) else {
        panic!("ProjectStore::open must refuse crafted restore journal");
    };
    assert_eq!(err.code, "invalid_args", "{err}");
    assert!(rebuild_from_log(&open_records).is_err());
}

#[test]
fn restore_snapshot_rejects_dangling_clip_asset_and_does_not_apply_in_part() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let mut bad = store.project.clone();
    // Add a valid marker alongside the dangling clip to prove nothing applies in part.
    bad.markers.push(Marker {
        id: "m_partial".into(),
        at_ms: 100,
        label: "should not apply".into(),
        note: None,
        color: None,
    });
    if let Clip::Media(clip) = &mut bad.track_mut("v1").unwrap().clips[0] {
        clip.asset = "../a_missing".into();
    } else {
        panic!("expected media clip");
    }
    let snapshot = timeline_snapshot(&bad).args;
    assert_refused_whole(&store, snapshot.clone(), "a_missing");

    // Also test legacy snapshot-era edit.restore (original.inverse = edit._set_timeline).
    let prior = store.log.read_all().unwrap();
    let mut original = prior.last().unwrap().clone();
    original.inverse = Some(InverseOp {
        verb: "edit._set_timeline".into(),
        args: snapshot,
    });
    let legacy = OpRecord {
        op_id: store.log.next_id().unwrap(),
        ts: "2026-11-30T00:00:00.000Z".into(),
        actor: actor(),
        verb: "edit.restore".into(),
        args: json!({"op_id": original.op_id}),
        rationale: None,
        effects: vec![],
        inverse: None,
        status: OpStatus::Applied,
    };
    let mut candidate = store.project.clone();
    let err = apply_record(&mut candidate, &legacy, &[original]).unwrap_err();
    assert_eq!(err.code, "invalid_args");
    assert_eq!(candidate, store.project);
}

#[test]
fn restore_snapshot_rejects_dangling_matte_bg_asset() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let mut bad = store.project.clone();
    if let Clip::Media(clip) = &mut bad.track_mut("v1").unwrap().clips[0] {
        clip.matte = Some(ClipMatte {
            mode: MatteMode::Replace,
            model: MatteModel::Rvm,
            bg: Some(MatteBg::Asset {
                asset: "../a_missing_bg".into(),
            }),
            quality: MatteQuality::Good,
            seed: None,
        });
    } else {
        panic!("expected media clip");
    }
    let snapshot = timeline_snapshot(&bad).args;
    assert_refused_whole(&store, snapshot, "a_missing_bg");
}

#[test]
fn restore_snapshot_rejects_dangling_and_invalid_nest_references() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = build_project(dir.path());
    store
        .apply(
            "edit.nest",
            json!({"clips":["c1"],"name":"Nested"}),
            actor(),
            None,
        )
        .unwrap();

    // 1. Clip points to nonexistent nest id.
    let mut bad = store.project.clone();
    if let Clip::Media(clip) = &mut bad.track_mut("v1").unwrap().clips[0] {
        clip.nest = Some("nest_missing".into());
        clip.asset = "nest_missing".into();
    }
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "nest_missing");

    // (A nest clip whose asset differs from the nest id is accepted: edit.replace
    // on a nest clip writes it. See own_project_shapes.rs.)

    // 2. Snapshot clears nests while track clip still references nest1.
    let mut bad = store.project.clone();
    bad.nests.clear();
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "nest1");

    // 3. Nest inside a nest (nested track clip sets nest: Some(...)).
    let mut bad = store.project.clone();
    bad.nests.push(Nest {
        id: "nest2".into(),
        name: None,
        tracks: vec![],
    });
    if let Clip::Media(inner) = &mut bad.nests[0].tracks[0].clips[0] {
        inner.nest = Some("nest2".into());
        inner.asset = "nest2".into();
    }
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "nest");
}

#[test]
fn restore_snapshot_rejects_invalid_references_and_filters_inside_nest_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = build_project(dir.path());
    store
        .apply(
            "edit.nest",
            json!({"clips":["c1"],"name":"Nested"}),
            actor(),
            None,
        )
        .unwrap();

    // 1. Dangling clip asset inside nest track.
    let mut bad = store.project.clone();
    if let Clip::Media(inner) = &mut bad.nests[0].tracks[0].clips[0] {
        inner.asset = "../a_missing_in_nest".into();
    }
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "a_missing_in_nest");

    // 2. Dangling matte bg asset inside nest track.
    let mut bad = store.project.clone();
    if let Clip::Media(inner) = &mut bad.nests[0].tracks[0].clips[0] {
        inner.matte = Some(ClipMatte {
            mode: MatteMode::Replace,
            model: MatteModel::Rvm,
            bg: Some(MatteBg::Asset {
                asset: "../a_missing_nest_bg".into(),
            }),
            quality: MatteQuality::Good,
            seed: None,
        });
    }
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "a_missing_nest_bg");

    // 3. Invalid blend mode inside nest track (filtergraph injection bypass).
    let mut bad = store.project.clone();
    bad.nests[0].tracks[0].blend_mode = Some("multiply;movie=evil.mp4".into());
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "blend mode");

    // 4. Invalid transition inside nest track (filtergraph injection bypass).
    let mut bad = store.project.clone();
    if let Clip::Media(inner) = &mut bad.nests[0].tracks[0].clips[0] {
        inner.xfade_kind = Some("wipeleft;movie=evil.mp4".into());
    }
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "transition");

    // 5. Inverted source range inside nest track.
    let mut bad = store.project.clone();
    if let Clip::Media(inner) = &mut bad.nests[0].tracks[0].clips[0] {
        inner.src_in_ms = 3000;
        inner.src_out_ms = 1000;
    }
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "inverted");
}

#[test]
fn restore_snapshot_rejects_mismatched_clip_to_track_and_duplicate_or_empty_ids() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());

    // (A caption clip on a video track is accepted: captions.add_text writes it
    // onto a video track that a person named txt1. See own_project_shapes.rs.)

    // 2. Media clip placed on a Caption track.
    let mut bad = store.project.clone();
    bad.tracks.push(Track {
        id: "cap1".into(),
        kind: TrackKind::Caption,
        clips: vec![Clip::Media(MediaClip {
            id: "c_wrong".into(),
            asset: "a1".into(),
            src_in_ms: 0,
            src_out_ms: 1000,
            effects: vec![],
            gain_db: 0.0,
            transform: None,
            crop: None,
            fade: None,
            xfade_in_ms: 0,
            xfade_kind: None,
            speed: 1.0,
            grade: None,
            grade_stack: vec![],
            grade_windows: vec![],
            matte: None,
            mask: None,
            reverse: false,
            freeze: None,
            animation: None,
            keyframes: vec![],
            eq: None,
            mute_ranges: vec![],
            stabilize: None,
            speed_ramp: None,
            input_color_space: None,
            nest: None,
            markers: vec![],
        })],
        gain_db: 0.0,
        gain_windows: vec![],
        blend_mode: None,
        visible: true,
        locked: false,
        muted: false,
        solo: false,
        pan: 0.0,
    });
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "caption track");

    // 3. Gap clip with invalid kind on a Video track.
    let mut bad = store.project.clone();
    bad.track_mut("v1").unwrap().clips.push(Clip::Gap(GapClip {
        kind: "not_a_gap".into(),
        duration_ms: 500,
    }));
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "gap");

    // 4. Inverted caption clip range.
    let mut bad = store.project.clone();
    bad.tracks.push(Track {
        id: "cap1".into(),
        kind: TrackKind::Caption,
        clips: vec![Clip::Caption(CaptionClip {
            id: "s1".into(),
            text: "inverted".into(),
            style_ref: None,
            range_ms: [2000, 1000],
        })],
        gain_db: 0.0,
        gain_windows: vec![],
        blend_mode: None,
        visible: true,
        locked: false,
        muted: false,
        solo: false,
        pan: 0.0,
    });
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "range");

    // 5. Duplicate track id.
    let mut bad = store.project.clone();
    let dup_track = bad.tracks[0].clone();
    bad.tracks.push(dup_track);
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "v1");

    // 6. Duplicate clip id across tracks.
    let mut bad = store.project.clone();
    let dup_clip = bad.tracks[0].clips[0].clone();
    bad.tracks[1].clips.push(dup_clip);
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "c1");

    // 7. Duplicate marker id.
    let mut bad = store.project.clone();
    bad.markers.push(Marker {
        id: "m1".into(),
        at_ms: 100,
        label: "a".into(),
        note: None,
        color: None,
    });
    bad.markers.push(Marker {
        id: "m1".into(),
        at_ms: 200,
        label: "b".into(),
        note: None,
        color: None,
    });
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "m1");

    // 8. Duplicate adjustment id.
    let mut bad = store.project.clone();
    bad.adjustments.push(Adjustment {
        id: "adj1".into(),
        range_ms: [0, 100],
        grade: None,
        effects: vec![],
    });
    bad.adjustments.push(Adjustment {
        id: "adj1".into(),
        range_ms: [100, 200],
        grade: None,
        effects: vec![],
    });
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "adj1");

    // 9. Duplicate nest id.
    let mut bad = store.project.clone();
    bad.nests.push(Nest {
        id: "nest1".into(),
        name: None,
        tracks: vec![],
    });
    bad.nests.push(Nest {
        id: "nest1".into(),
        name: None,
        tracks: vec![],
    });
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "nest1");
}

#[test]
fn restore_snapshot_rejects_dangling_recording_and_transcript_ignore_assets() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());

    // 1. RecordingTake referencing a missing screen asset.
    let mut bad = store.project.clone();
    bad.recordings.push(
        serde_json::from_value(json!({
            "id": "take-1",
            "capture_folder": "/cap",
            "source": "screen.mp4",
            "events": "events.json",
            "pending_plan": "plan.json",
            "applied_plan": "plan.json",
            "clip_ids": ["c1"],
            "asset": "../a_missing_recording",
            "segments": []
        }))
        .unwrap(),
    );
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "a_missing_recording");

    // 2. RecordingTake referencing a missing camera_asset.
    let mut bad = store.project.clone();
    bad.recordings.push(
        serde_json::from_value(json!({
            "id": "take-1",
            "capture_folder": "/cap",
            "source": "screen.mp4",
            "events": "events.json",
            "pending_plan": "plan.json",
            "applied_plan": "plan.json",
            "clip_ids": ["c1"],
            "asset": "a1",
            "camera_asset": "../a_missing_camera",
            "segments": []
        }))
        .unwrap(),
    );
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "a_missing_camera");

    // 3. TranscriptIgnore referencing a missing asset.
    let mut bad = store.project.clone();
    bad.transcript_ignores.push(TranscriptIgnore {
        asset: "../a_missing_ignore".into(),
        word_range: [0, 3],
    });
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "a_missing_ignore");

    // 4. TranscriptIgnore with inverted word range.
    let mut bad = store.project.clone();
    bad.transcript_ignores.push(TranscriptIgnore {
        asset: "a1".into(),
        word_range: [5, 2],
    });
    assert_refused_whole(&store, timeline_snapshot(&bad).args, "word_range");
}

#[test]
fn restore_record_removing_asset_still_used_by_snapshot_is_accepted() {
    // media.remove sits outside the undo stack, so a person's own history can
    // restore a clip whose asset was removed afterwards: the record is
    // accepted and the project opens (see own_project_shapes.rs).
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let before = store.project.clone();
    let prior = store.log.read_all().unwrap();
    let snapshot = timeline_snapshot(&store.project).args;

    for verb in ["project.revert", "project.undo", "project.redo"] {
        let mut record = restore_record(
            store.log.next_id().unwrap(),
            verb,
            "restored_timeline",
            snapshot.clone(),
        );
        record.effects[0]
            .detail
            .insert("removed_assets".into(), json!(["a1"]));
        let mut candidate = before.clone();
        apply_record(&mut candidate, &record, &prior)
            .unwrap_or_else(|e| panic!("{verb} removing referenced asset must replay: {e}"));
        assert!(!candidate.assets.contains_key("a1"));

        if verb == "project.revert" {
            let mut records = prior.clone();
            records.push(record);
            let crafted = write_crafted_project(&records);
            ProjectStore::open(crafted.path())
                .unwrap_or_else(|e| panic!("{verb}: open refused: {e}"));
        }
    }
}

#[test]
fn sequence_create_replay_rejects_dangling_asset_in_received_journal() {
    let dir = tempfile::tempdir().unwrap();
    let store = build_project(dir.path());
    let prior = store.log.read_all().unwrap();
    let mut seq_project = store.project.clone();
    if let Clip::Media(clip) = &mut seq_project.track_mut("v1").unwrap().clips[0] {
        clip.asset = "../a_missing_seq".into();
    }
    let bad_seq = OpRecord {
        op_id: store.log.next_id().unwrap(),
        ts: "2026-11-30T00:00:00.000Z".into(),
        actor: actor(),
        verb: "project.sequence_create".into(),
        args: json!({"name": "Forged", "from": "active"}),
        rationale: None,
        effects: vec![OpEffect {
            track: None,
            detail: json!({
                "sequence": {
                    "id": "seq2",
                    "name": "Forged",
                    "settings": seq_project.settings,
                    "tracks": seq_project.tracks,
                    "markers": seq_project.markers,
                    "caption_styles": seq_project.caption_styles,
                    "comments": seq_project.comments,
                    "adjustments": seq_project.adjustments,
                    "nests": seq_project.nests,
                    "transcript_ignores": seq_project.transcript_ignores,
                }
            })
            .as_object()
            .unwrap()
            .clone(),
        }],
        inverse: None,
        status: OpStatus::Applied,
    };
    let mut records = prior.clone();
    records.push(bad_seq);
    let crafted = write_crafted_project(&records);
    let Err(err) = ProjectStore::open(crafted.path()) else {
        panic!("forged sequence_create must fail open");
    };
    assert_eq!(err.code, "invalid_args", "{err}");
    assert!(rebuild_from_log(&records).is_err());
}
