use super::*;
use crate::ops::ActorKind;

fn actor() -> Actor {
    Actor {
        kind: ActorKind::Agent,
        name: "landing-test".into(),
        via: "test".into(),
        request: None,
    }
}

fn media(path: &str, duration_ms: u64) -> Asset {
    Asset {
        full_file_digest: None,
        path: path.into(),
        hash: format!("sha256:{path}"),
        probe: Some(json!({"duration_ms": duration_ms})),
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    }
}

fn timeline(store: &ProjectStore) -> String {
    serde_json::to_string(&timeline_snapshot(&store.project).args).unwrap()
}

/// Screen on v1 and a1t, a clip marker, a camera track with clip and look,
/// and the take link: the shape a polished recording with a camera stages.
fn stage(store: &ProjectStore) -> Result<RecordingLanding, CutError> {
    let mut landing = RecordingLanding::new(&store.project);
    let clip = crate::edit::new_clip_id(landing.project());
    landing.apply(
        "edit.insert",
        json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,3000],"ripple":false}),
    )?;
    landing.apply(
        "edit._set_clip_markers",
        json!({"clip": clip, "markers":[{"id":"cm1","source_ms":500,"label":"Step"}]}),
    )?;
    landing.apply(
        "edit.insert",
        json!({"asset":"a1","track":"a1t","at_ms":0,"src_range_ms":[0,3000],"ripple":false}),
    )?;
    let camera = landing.place_camera(CameraStaging {
        asset_id: "a2".into(),
        track_id: "Camera_1".into(),
        visible: true,
        window: Some((500, 1000)),
        look: None,
    })?;
    assert!(camera.is_some());
    landing.apply(
        "screen_record.take_link",
        json!({"recording":{"id":"take-1","capture_folder":"/cap","source":"/cap/source.mp4","events":"/cap/events.json","pending_plan":"/cap/plan.json","applied_plan":"/cap/plan.json","clip_ids":[clip],"asset":"a1","camera_clip":camera,"camera_asset":"a2","segments":[]}}),
    )?;
    Ok(landing)
}

fn project_with_assets() -> (tempfile::TempDir, ProjectStore) {
    let root = tempfile::tempdir().unwrap();
    let mut store = ProjectStore::create(root.path(), "landing", None).unwrap();
    store
        .record_import(None, media("/cap/screen.mp4", 3000), actor(), None)
        .unwrap();
    store
        .record_import(None, media("/cap/camera.mp4", 1000), actor(), None)
        .unwrap();
    (root, store)
}

#[test]
fn a_whole_landing_is_one_history_step_that_undoes_redoes_and_replays() {
    let (_root, mut store) = project_with_assets();
    store
        .apply(
            "edit.add_marker",
            json!({"at_ms": 100, "label": "older edit"}),
            actor(),
            None,
        )
        .unwrap();
    let before_timeline = timeline(&store);
    let before_steps = store.undo_history.len();
    let landing = stage(&store).unwrap();
    let op = store
        .commit_recording_landing(landing, actor(), Some("Recording added".into()))
        .unwrap()
        .expect("a staged landing commits");
    assert_eq!(store.undo_history.len(), before_steps + 1);
    assert_eq!(store.undo_history.last(), Some(&op.op_id));
    let landed = timeline(&store);
    assert_eq!(store.project.recordings.len(), 1);
    let camera_media = store
        .project
        .track("Camera_1")
        .unwrap()
        .clips
        .iter()
        .filter(|clip| matches!(clip, crate::types::Clip::Media(m) if m.asset == "a2"))
        .count();
    assert_eq!(camera_media, 1, "the camera clip follows its leading gap");

    store.undo(actor()).unwrap();
    assert_eq!(
        timeline(&store),
        before_timeline,
        "one undo removes all of it"
    );
    assert_eq!(store.project.markers.len(), 1, "the older edit stays");
    assert!(store.project.assets.contains_key("a1") && store.project.assets.contains_key("a2"));
    store.redo(actor()).unwrap();
    assert_eq!(timeline(&store), landed, "one redo brings all of it back");

    let rebuilt = rebuild_from_log(&store.log.read_all().unwrap()).unwrap();
    assert_eq!(
        serde_json::to_string(&timeline_snapshot(&rebuilt).args).unwrap(),
        landed
    );
    let dir = store.dir.clone();
    let history = store.undo_history.clone();
    drop(store);
    let mut reopened = ProjectStore::open(&dir).unwrap();
    assert_eq!(timeline(&reopened), landed);
    assert_eq!(
        reopened.undo_history, history,
        "the single step survives reopen"
    );
    reopened.undo(actor()).unwrap();
    assert_eq!(timeline(&reopened), before_timeline);
    reopened.revert(&op.op_id, actor()).unwrap();
    assert_eq!(
        timeline(&reopened),
        landed,
        "restore this point after the recording"
    );
}

#[test]
fn a_failed_step_commits_nothing() {
    let (_root, mut store) = project_with_assets();
    store
        .apply(
            "edit.track_lock",
            json!({"track": "a1t", "on": true}),
            actor(),
            None,
        )
        .unwrap();
    let journal = store.log.read_all().unwrap().len();
    let before = serde_json::to_string(&store.project).unwrap();
    let error = stage(&store).err().expect("the locked sound track refuses");
    assert_eq!(error.code, codes::CONFLICT, "{error:?}");
    assert_eq!(store.log.read_all().unwrap().len(), journal);
    assert_eq!(serde_json::to_string(&store.project).unwrap(), before);
}

#[test]
fn a_landing_staged_against_an_older_project_is_refused() {
    let (_root, mut store) = project_with_assets();
    let landing = stage(&store).unwrap();
    store
        .apply(
            "edit.add_marker",
            json!({"at_ms": 100, "label": "arrived meanwhile"}),
            actor(),
            None,
        )
        .unwrap();
    let journal = store.log.read_all().unwrap().len();
    let error = store
        .commit_recording_landing(landing, actor(), None)
        .unwrap_err();
    assert_eq!(error.code, codes::CONFLICT);
    assert!(error.suggested_action.is_some());
    assert_eq!(store.log.read_all().unwrap().len(), journal);
}

#[test]
fn an_empty_landing_commits_nothing() {
    let (_root, mut store) = project_with_assets();
    let journal = store.log.read_all().unwrap().len();
    let landing = RecordingLanding::new(&store.project);
    assert!(store
        .commit_recording_landing(landing, actor(), None)
        .unwrap()
        .is_none());
    assert_eq!(store.log.read_all().unwrap().len(), journal);
}

/// A project written by a 0.6.200 candidate before this change: the screen
/// clip is its own step and the camera is the old atomic camera record that
/// carries the camera asset. It still opens, its camera Undo removes the
/// camera asset and track as before, and Redo restores them.
#[test]
fn an_older_candidate_camera_record_still_replays_undoes_and_redoes() {
    let root = tempfile::tempdir().unwrap();
    let mut store = ProjectStore::create(root.path(), "older", None).unwrap();
    store
        .record_import(None, media("/cap/screen.mp4", 3000), actor(), None)
        .unwrap();
    store
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,3000],"ripple":false}),
            actor(),
            Some("auto-place: first import becomes the timeline".into()),
        )
        .unwrap();
    let screen_only = timeline(&store);
    // The record shape the removed live camera commit wrote.
    let mut next = store.project.clone();
    let camera = media("/cap/camera.mp4", 1000);
    next.assets.insert("a2".into(), camera.clone());
    let insert = json!({"asset":"a2","track":"v_camera_1","at_ms":500,"src_range_ms":[0,1000],"ripple":false});
    let steps = vec![
        InverseOp {
            verb: "edit.add_track".into(),
            args: json!({"kind":"video","id":"v_camera_1"}),
        },
        InverseOp {
            verb: "edit.track_visible".into(),
            args: json!({"track":"v_camera_1","on":false}),
        },
        InverseOp {
            verb: "edit.insert".into(),
            args: insert.clone(),
        },
    ];
    let mut effects = Vec::new();
    for step in &steps {
        effects.extend(apply_edit_verb(&mut next, &step.verb, &step.args).unwrap());
    }
    effects.push(edit::fx(
        None,
        json!({"atomic_camera_placement": {"asset_id":"a2", "asset":camera, "steps":steps}}),
    ));
    let op_id = store.log.next_id().unwrap();
    effects.push(edit::fx(
        None,
        json!({"group_id": format!("camera-placement-{op_id}")}),
    ));
    let op = OpRecord {
        op_id,
        ts: OpRecord::now_ts(),
        actor: actor(),
        verb: "edit.insert".into(),
        args: insert,
        rationale: Some("auto: synchronized camera placement".into()),
        effects,
        inverse: None,
        status: OpStatus::Applied,
    };
    store.commit_staged(next, &op).unwrap();
    let with_camera = timeline(&store);
    let dir = store.dir.clone();
    drop(store);

    let mut reopened = ProjectStore::open(&dir).unwrap();
    assert_eq!(timeline(&reopened), with_camera, "the old record replays");
    assert_eq!(reopened.undo_history.len(), 3, "baseline, screen, camera");
    reopened.undo(actor()).unwrap();
    assert_eq!(
        timeline(&reopened),
        screen_only,
        "the old camera step undoes alone"
    );
    assert!(
        !reopened.project.assets.contains_key("a2"),
        "as before, its asset goes with it"
    );
    reopened.redo(actor()).unwrap();
    assert_eq!(timeline(&reopened), with_camera);
    assert!(reopened.project.assets.contains_key("a2"));
    reopened.undo(actor()).unwrap();
    reopened.undo(actor()).unwrap();
    assert!(reopened.project.tracks.iter().all(|t| t.clips.is_empty()));
}

/// A committed real landing and the journal it sits in.
fn committed_landing() -> (tempfile::TempDir, ProjectStore, OpRecord) {
    let (root, mut store) = project_with_assets();
    let landing = stage(&store).unwrap();
    let op = store
        .commit_recording_landing(landing, actor(), Some("Recording added".into()))
        .unwrap()
        .unwrap();
    (root, store, op)
}

/// The same record with its steps replaced.
fn forged(op: &OpRecord, steps: Value) -> OpRecord {
    let mut forged = op.clone();
    for effect in &mut forged.effects {
        if let Some(detail) = effect.detail.get_mut(DETAIL) {
            detail["steps"] = steps.clone();
        }
    }
    forged
}

fn replay_error(store: &ProjectStore, op: &OpRecord) -> CutError {
    let mut ops = store.log.read_all().unwrap();
    ops.pop();
    ops.push(op.clone());
    let error = rebuild_from_log(&ops).expect_err("a forged landing must not replay");
    assert_eq!(error.code, codes::CONFLICT, "{error:?}");
    assert!(error.suggested_action.is_some(), "{error:?}");
    error
}

#[test]
fn a_saved_landing_replays_only_the_steps_a_landing_writes() {
    let (_root, store, op) = committed_landing();
    // The real record replays.
    assert!(rebuild_from_log(&store.log.read_all().unwrap()).is_ok());
    let timeline = json!({"tracks": [], "markers": []});
    for (steps, cause) in [
        (
            json!([{"verb": "edit._set_timeline", "args": timeline}]),
            "'edit._set_timeline' is not a step a recording landing writes",
        ),
        (
            json!([{"verb": "edit.no_such_verb", "args": {}}]),
            "'edit.no_such_verb' is not a step a recording landing writes",
        ),
        (
            Value::Array(vec![
                json!({"verb": "edit.track_visible", "args": {"track": "v1", "on": true}});
                MAX_LANDING_STEPS + 1
            ]),
            "a recording landing has 65 steps; it must have 1 to 64",
        ),
        (
            json!([]),
            "a recording landing has 0 steps; it must have 1 to 64",
        ),
        (
            json!({"verb": "edit.insert", "args": {}}),
            "recording landing steps are not a list",
        ),
        (
            json!([{"args": {}}]),
            "a recording landing step is malformed",
        ),
    ] {
        let error = replay_error(&store, &forged(&op, steps));
        assert!(error.cause.starts_with(cause), "{cause}: {error:?}");
    }
}

#[test]
fn a_project_with_a_forged_landing_does_not_open() {
    let (_root, mut store, op) = committed_landing();
    let dir = store.dir.clone();
    let mut bad = forged(
        &op,
        json!([{"verb": "edit._set_timeline", "args": {"tracks": []}}]),
    );
    bad.op_id = store.log.next_id().unwrap();
    store.commit_staged(store.project.clone(), &bad).unwrap();
    drop(store);
    let error = ProjectStore::open(&dir).expect_err("the forged record fails the open");
    assert_eq!(error.code, codes::CONFLICT, "{error:?}");
    assert!(
        error
            .cause
            .contains("is not a step a recording landing writes"),
        "{error:?}"
    );
    assert!(error.suggested_action.is_some());
}

#[test]
fn a_live_landing_stages_only_its_own_steps() {
    let (_root, store) = project_with_assets();
    let mut landing = RecordingLanding::new(&store.project);
    let error = landing
        .apply("edit._set_timeline", json!({"tracks": []}))
        .unwrap_err();
    assert_eq!(error.code, codes::INVALID_ARGS);
    assert!(error.suggested_action.is_some());
    for _ in 0..MAX_LANDING_STEPS {
        landing
            .apply("edit.track_visible", json!({"track": "v1", "on": true}))
            .unwrap();
    }
    assert!(landing
        .apply("edit.track_visible", json!({"track": "v1", "on": true}))
        .is_err());
}

/// Clip markers ride in one step whatever their number: a landing whose clip
/// carries 500 markers still has the steps of a plain landing and replays.
#[test]
fn many_clip_markers_do_not_add_steps() {
    let (_root, mut store) = project_with_assets();
    let mut landing = RecordingLanding::new(&store.project);
    let clip = crate::edit::new_clip_id(landing.project());
    landing
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,3000],"ripple":false}),
        )
        .unwrap();
    let markers: Vec<Value> = (0..500)
        .map(|n| json!({"id": format!("cm{}", n + 1), "source_ms": n * 5, "label": format!("Step {n}")}))
        .collect();
    landing
        .apply(
            "edit._set_clip_markers",
            json!({"clip": clip, "markers": markers}),
        )
        .unwrap();
    let op = store
        .commit_recording_landing(landing, actor(), None)
        .unwrap()
        .unwrap();
    let detail = op
        .effects
        .iter()
        .find_map(|effect| effect.detail.get(DETAIL))
        .unwrap();
    assert_eq!(detail["steps"].as_array().unwrap().len(), 2);
    let rebuilt = rebuild_from_log(&store.log.read_all().unwrap()).unwrap();
    assert_eq!(
        timeline_snapshot(&rebuilt).args,
        timeline_snapshot(&store.project).args
    );
}
