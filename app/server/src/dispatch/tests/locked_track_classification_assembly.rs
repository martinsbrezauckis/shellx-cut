//! Reviewed Assemble plans must refuse a locked destination without landing an edit.
use super::*;

async fn assembled_state(name: &str, width: u32, height: u32) -> (tempfile::TempDir, AppState) {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = root.path().join(format!("{name}.cutproj"));
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":name,"dir":project_dir,"settings":{"width":width,"height":height}}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{name}: project fixture: {:?}", created.error);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some("a1".into()),
                cut_core::Asset {
            full_file_digest: None,
                    path: "/fixture/assemble.mp4".into(),
                    hash: "sha256:assemble".into(),
                    probe: Some(json!({"kind":"video","width":1920,"height":1080,"duration_ms":8000,"has_audio":true})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                test_actor(),
                None,
            )
            .unwrap();
        store.project.assets.get_mut("a1").unwrap().transcript =
            Some("receipts/a1.words.json".into());
    }
    let receipts = project_dir.join("receipts");
    std::fs::create_dir_all(&receipts).unwrap();
    std::fs::write(
        receipts.join("a1.words.json"),
        serde_json::to_vec(&json!({
            "asset":"a1","model":"test","language":"en",
            "words":[
                {"idx":0,"word":"welcome","start_ms":100,"end_ms":350,"confidence":0.9},
                {"idx":1,"word":"to","start_ms":400,"end_ms":520,"confidence":0.9},
                {"idx":2,"word":"the","start_ms":560,"end_ms":680,"confidence":0.9},
                {"idx":3,"word":"product","start_ms":720,"end_ms":980,"confidence":0.9},
                {"idx":4,"word":"demo","start_ms":1030,"end_ms":1280,"confidence":0.9},
                {"idx":5,"word":"where","start_ms":1380,"end_ms":1580,"confidence":0.9},
                {"idx":6,"word":"editing","start_ms":1620,"end_ms":1890,"confidence":0.9},
                {"idx":7,"word":"stays","start_ms":1930,"end_ms":2120,"confidence":0.9},
                {"idx":8,"word":"simple","start_ms":2170,"end_ms":2450,"confidence":0.9}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "{name}: lock fixture: {:?}", locked.error);
    (root, state)
}

fn plan_request(verb: &str) -> Value {
    match verb {
        "assemble.repurpose" => json!({"asset":"a1","count":1,"target_ms":3000}),
        "assemble.shorts" => json!({"asset":"a1","count":1,"target_ms":3000,"aspect":"9:16"}),
        "assemble.from_script" => json!({
            "asset":"a1",
            "script":"welcome to the product demo\nediting stays simple",
            "min_score":0.7
        }),
        _ => panic!("unknown Assemble fixture: {verb}"),
    }
}

#[tokio::test]
async fn reviewed_assemble_apply_refuses_locked_video_without_state_change() {
    reviewed_assemble_apply_refuses_locked_video_without_state_change_case().await;
}

pub(super) async fn reviewed_assemble_apply_refuses_locked_video_without_state_change_case() {
    for (verb, name, width, height) in [
        ("assemble.repurpose", "locked-repurpose", 1920, 1080),
        ("assemble.shorts", "locked-shorts", 1080, 1920),
        ("assemble.from_script", "locked-script", 1920, 1080),
    ] {
        let (_root, state) = assembled_state(name, width, height).await;
        let request = plan_request(verb);
        let plan = dispatch(&state, verb, request.clone(), test_actor()).await;
        assert!(plan.ok, "{verb}: valid plan: {:?}", plan.error);
        let plan = plan.result.unwrap();
        let binding = plan["plan_binding"].clone();
        assert!(binding.is_object(), "{verb}: no reviewed plan binding");
        let (before_project, before_ops, before_cache, before_log) = {
            let guard = state.project.read().await;
            let store = guard.as_ref().unwrap();
            (
                serde_json::to_vec(&store.project).unwrap(),
                store.log.read_all().unwrap(),
                std::fs::read(store.dir.join("project.json")).unwrap(),
                std::fs::read(store.dir.join("ops.jsonl")).unwrap(),
            )
        };
        let mut apply = request;
        apply["apply"] = binding.clone();
        apply["request_id"] = json!(format!("locked-assemble-{verb}"));
        apply["expected_revision"] = binding["project_revision"].clone();
        let refused = dispatch(&state, verb, apply, test_actor()).await;
        assert!(!refused.ok, "{verb} edited a locked track");
        let error = refused.error.expect("locked destination refusal");
        assert_eq!(error.code, error_codes::CONFLICT, "{verb}: {error:?}");
        assert!(
            error.cause.contains("v1") && error.cause.contains("locked"),
            "{verb}: {error:?}"
        );
        let action = error.suggested_action.as_deref().unwrap_or_default();
        assert!(
            action.contains("edit.track_lock")
                && action.contains("v1")
                && action.contains("on:false"),
            "{verb}: {action}"
        );
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert_eq!(
            serde_json::to_vec(&store.project).unwrap(),
            before_project,
            "{verb}: project"
        );
        assert_eq!(store.log.read_all().unwrap(), before_ops, "{verb}: op log");
        assert_eq!(
            std::fs::read(store.dir.join("project.json")).unwrap(),
            before_cache,
            "{verb}: project file"
        );
        assert_eq!(
            std::fs::read(store.dir.join("ops.jsonl")).unwrap(),
            before_log,
            "{verb}: log file"
        );
        drop(guard);
        let unlocked = dispatch(
            &state,
            "edit.track_lock",
            json!({"track":"v1","on":false}),
            test_actor(),
        )
        .await;
        assert!(unlocked.ok, "{verb}: unlock fixture: {:?}", unlocked.error);
        let fresh = dispatch(&state, verb, plan_request(verb), test_actor()).await;
        assert!(fresh.ok, "{verb}: fresh unlocked plan: {:?}", fresh.error);
        let binding = fresh.result.unwrap()["plan_binding"].clone();
        let mut apply = plan_request(verb);
        apply["apply"] = binding.clone();
        apply["request_id"] = json!(format!("unlocked-assemble-{verb}"));
        apply["expected_revision"] = binding["project_revision"].clone();
        let applied = dispatch(&state, verb, apply, test_actor()).await;
        assert!(applied.ok, "{verb}: unlocked apply: {:?}", applied.error);
    }
}

#[tokio::test]
async fn generate_insert_keeps_locked_title_content_unchanged() {
    generate_insert_keeps_locked_title_content_unchanged_case().await;
}

pub(super) async fn generate_insert_keeps_locked_title_content_unchanged_case() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"locked-generate","dir":root.path().join("locked-generate.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "Generate project fixture: {:?}", created.error);
    let added = dispatch(
        &state,
        "edit.add_track",
        json!({"kind":"video","id":"title1"}),
        test_actor(),
    )
    .await;
    assert!(added.ok, "Generate title fixture: {:?}", added.error);
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"title1","on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "Generate lock fixture: {:?}", locked.error);
    let before = {
        let guard = state.project.read().await;
        serde_json::to_vec(
            &guard
                .as_ref()
                .unwrap()
                .project
                .track("title1")
                .unwrap()
                .clips,
        )
        .unwrap()
    };
    let response = dispatch(
        &state,
        "generate.insert",
        json!({"id":"builtin.lower-third.clean","params":{"name":"A"},"track":"title1"}),
        test_actor(),
    )
    .await;
    assert!(!response.ok, "Generate inserted onto a locked title track");
    let error = response.error.expect("Generate locked-track refusal");
    assert_eq!(error.code, error_codes::CONFLICT, "{error:?}");
    assert!(
        error.cause.contains("title1") && error.cause.contains("locked"),
        "{error:?}"
    );
    let action = error.suggested_action.as_deref().unwrap_or_default();
    assert!(
        action.contains("edit.track_lock") && action.contains("title1"),
        "{action}"
    );
    let guard = state.project.read().await;
    let after = serde_json::to_vec(
        &guard
            .as_ref()
            .unwrap()
            .project
            .track("title1")
            .unwrap()
            .clips,
    )
    .unwrap();
    assert_eq!(before, after, "Generate changed locked title content");
    drop(guard);
    let unlocked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"title1","on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "Generate unlock fixture: {:?}", unlocked.error);
    let applied = dispatch(
        &state,
        "generate.insert",
        json!({"id":"builtin.lower-third.clean","params":{"name":"A"},"track":"title1"}),
        test_actor(),
    )
    .await;
    assert!(applied.ok, "Generate unlocked insert: {:?}", applied.error);
}

#[tokio::test]
async fn motion_editable_import_keeps_locked_video_content_unchanged() {
    motion_editable_import_keeps_locked_video_content_unchanged_case().await;
}

pub(super) async fn motion_editable_import_keeps_locked_video_content_unchanged_case() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"locked-motion","dir":root.path().join("locked-motion.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "Motion project fixture: {:?}", created.error);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some("a1".into()),
                cut_core::Asset {
                    full_file_digest: None,
                    path: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("assets/first-edit-sample.mp4")
                        .display()
                        .to_string(),
                    hash: "sha256:motion-fixture".into(),
                    probe: Some(
                        json!({"kind":"video","width":1920,"height":1080,"duration_ms":1000}),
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
    let plan_path = root.path().join("editable-plan.json");
    std::fs::write(
        &plan_path,
        serde_json::to_vec_pretty(&json!({
            "schema":"shellx-motion/cut-import-plan@1",
            "ok":true,
            "packageId":"pkg-locked",
            "motionId":"motion-locked",
            "targetId":"shellx-cut",
            "mode":"editable_lowering",
            "operations":[{
                "verb":"cut.media.create",
                "sourceLayerId":"footage",
                "startMs":0,
                "durationMs":200,
                "payload":{
                    "kind":"video",
                    "source":"cut-asset:a1",
                    "fit":"cover",
                    "trimStartMs":0,
                    "trimDurationMs":200,
                    "playbackRate":1,
                    "includeAudio":false,
                    "transform":{"scale":1,"rotation":0},
                    "style":{}
                }
            }],
            "unsupported":[],
            "document":{"width":1920,"height":1080,"fps":30,"durationMs":200},
            "receipt":{
                "schema":"shellx-motion/receipt@1",
                "id":"locked-editable",
                "operation":"cut.import.plan",
                "status":"passed",
                "packageId":"pkg-locked",
                "inputHashes":{},
                "createdAt":"2026-07-12T00:00:00Z",
                "lane":"cut",
                "output":{"mode":"editable_lowering"},
                "warnings":[]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let preview = dispatch(
        &state,
        "motion.apply_import",
        json!({"path":plan_path,"dryRun":true}),
        test_actor(),
    )
    .await;
    assert!(
        preview.ok,
        "Motion plan fixture is invalid: {:?}",
        preview.error
    );
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "Motion lock fixture: {:?}", locked.error);
    let before = {
        let guard = state.project.read().await;
        serde_json::to_vec(&guard.as_ref().unwrap().project.track("v1").unwrap().clips).unwrap()
    };
    let history_before = {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        (store.undo_history.clone(), store.undo_pos)
    };
    let response = dispatch(
        &state,
        "motion.apply_import",
        json!({"path":plan_path,"dryRun":false}),
        test_actor(),
    )
    .await;
    assert!(!response.ok, "Motion imported onto a locked video track");
    {
        // A refused import leaves the Undo history as if it never happened;
        // a rollback it needed is no history step.
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert_eq!((store.undo_history.clone(), store.undo_pos), history_before);
        let rollbacks = store
            .log
            .read_all()
            .unwrap()
            .iter()
            .filter(|op| op.verb == "project.revert")
            .count();
        eprintln!("MOTION-REFUSAL rollback records: {rollbacks}");
    }
    let error = response.error.expect("Motion locked-track refusal");
    assert_eq!(error.code, error_codes::CONFLICT, "{error:?}");
    assert!(
        error.cause.contains("v1") && error.cause.contains("locked"),
        "{error:?}"
    );
    let action = error.suggested_action.as_deref().unwrap_or_default();
    assert!(
        action.contains("edit.track_lock") && action.contains("v1"),
        "{action}"
    );
    let guard = state.project.read().await;
    let after =
        serde_json::to_vec(&guard.as_ref().unwrap().project.track("v1").unwrap().clips).unwrap();
    assert_eq!(before, after, "Motion changed locked video content");
    drop(guard);
    let unlocked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "Motion unlock fixture: {:?}", unlocked.error);
    let applied = dispatch(
        &state,
        "motion.apply_import",
        json!({"path":plan_path,"dryRun":false}),
        test_actor(),
    )
    .await;
    assert!(applied.ok, "Motion unlocked import: {:?}", applied.error);
}
