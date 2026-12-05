//! Additional project import paths with a real locked timeline.
use super::*;

#[tokio::test]
async fn otio_replace_refuses_locked_video_and_succeeds_after_unlock() {
    otio_replace_refuses_locked_video_and_succeeds_after_unlock_case().await;
}

pub(super) async fn otio_replace_refuses_locked_video_and_succeeds_after_unlock_case() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project_dir = root.path().join("locked-otio.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"locked-otio","dir":project_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "OTIO project fixture: {:?}", created.error);
    {
        let mut guard = state.project.write().await;
        guard
            .as_mut()
            .unwrap()
            .record_import(
                Some("a1".into()),
                cut_core::Asset {
                    full_file_digest: None,
                    path: "/fixture/existing.mp4".into(),
                    hash: "sha256:existing".into(),
                    probe: Some(
                        json!({"kind":"video","duration_ms":5000,"width":1920,"height":1080}),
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
    let placed = dispatch(
        &state,
        "edit.insert",
        json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,1000],"ripple":false}),
        test_actor(),
    )
    .await;
    assert!(placed.ok, "OTIO clip fixture: {:?}", placed.error);
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "OTIO lock fixture: {:?}", locked.error);
    let otio = root.path().join("replacement.otio");
    std::fs::write(
        &otio,
        serde_json::to_vec(&json!({
            "OTIO_SCHEMA":"Timeline.1",
            "name":"Replacement",
            "global_start_time":{"OTIO_SCHEMA":"RationalTime.1","rate":30.0,"value":0},
            "tracks":{"OTIO_SCHEMA":"Stack.1","children":[{
                "OTIO_SCHEMA":"Track.1","name":"Picture 1","kind":"Video","children":[{
                    "OTIO_SCHEMA":"Clip.1","name":"offline replacement",
                    "source_range":{
                        "OTIO_SCHEMA":"TimeRange.1",
                        "start_time":{"OTIO_SCHEMA":"RationalTime.1","rate":30.0,"value":0},
                        "duration":{"OTIO_SCHEMA":"RationalTime.1","rate":30.0,"value":60}
                    },
                    "media_reference":{
                        "OTIO_SCHEMA":"ExternalReference.1",
                        "target_url":"file:///definitely/missing/offline.mov"
                    }
                }]
            }]}
        }))
        .unwrap(),
    )
    .unwrap();
    let preview = dispatch(
        &state,
        "import.otio",
        json!({"path":otio,"mode":"preview"}),
        test_actor(),
    )
    .await;
    assert!(preview.ok, "OTIO preview fixture: {:?}", preview.error);
    let hash = preview.result.unwrap()["source_hash"].clone();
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
    let refused = dispatch(
        &state,
        "import.otio",
        json!({"path":otio,"mode":"replace","expected_hash":hash}),
        test_actor(),
    )
    .await;
    assert!(!refused.ok, "OTIO replaced a locked timeline");
    let error = refused.error.expect("OTIO locked-track refusal");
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
    {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert_eq!(serde_json::to_vec(&store.project).unwrap(), before_project);
        assert_eq!(store.log.read_all().unwrap(), before_ops);
        assert_eq!(
            std::fs::read(store.dir.join("project.json")).unwrap(),
            before_cache
        );
        assert_eq!(
            std::fs::read(store.dir.join("ops.jsonl")).unwrap(),
            before_log
        );
    }
    let unlocked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "OTIO unlock fixture: {:?}", unlocked.error);
    let applied = dispatch(
        &state,
        "import.otio",
        json!({"path":otio,"mode":"replace","expected_hash":hash}),
        test_actor(),
    )
    .await;
    assert!(applied.ok, "OTIO unlocked replace: {:?}", applied.error);
}

#[cfg(unix)]
struct MotionEnvRestore {
    key: &'static str,
    old: Option<std::ffi::OsString>,
}

#[cfg(unix)]
impl MotionEnvRestore {
    fn set(key: &'static str, value: &std::path::Path) -> Self {
        let old = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, old }
    }
}

#[cfg(unix)]
impl Drop for MotionEnvRestore {
    fn drop(&mut self) {
        match self.old.take() {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn motion_template_and_script_refuse_locked_title_and_succeed_after_unlock() {
    motion_template_and_script_refuse_locked_title_and_succeed_after_unlock_case().await;
}

#[cfg(unix)]
pub(super) async fn motion_template_and_script_refuse_locked_title_and_succeed_after_unlock_case() {
    use std::os::unix::fs::PermissionsExt;

    let _env_lock = crate::motion_bridge::MOTION_ENV_LOCK.lock().await;
    for verb in ["motion.template_to_cut", "motion.script_to_cut"] {
        let root = tempfile::tempdir().unwrap();
        let cli = root.path().join("motion-cli.sh");
        let connector_file = root.path().join("connector.json");
        let templates = root.path().join("templates");
        let package = templates.join("editable-lower-third");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("manifest.json"), b"{}\n").unwrap();
        let render = root.path().join("motion-render.mp4");
        std::fs::write(&render, b"fixture Motion output").unwrap();
        let plan = root.path().join("motion-plan.json");
        std::fs::write(&plan, r##"{
          "schema":"shellx-motion/cut-import-plan@1", "ok":true,
          "packageId":"pkg-fixture", "motionId":"motion-fixture", "targetId":"shellx-cut",
          "mode":"editable_lowering", "unsupported":[],
          "document":{"width":1920,"height":1080,"fps":30,"durationMs":200},
          "operations":[{"verb":"cut.shape.create","sourceLayerId":"panel","startMs":0,"durationMs":200,"payload":{"shape":"rounded-rect","fill":"#112233","transform":{"x":64,"y":108,"width":960,"height":216}}}],
          "receipt":{"schema":"shellx-motion/receipt@1","id":"fixture","operation":"cut.import.plan","status":"passed","packageId":"pkg-fixture","inputHashes":{},"createdAt":"2026-07-12T00:00:00Z","lane":"cut","output":{"mode":"editable_lowering"},"warnings":[]}
        }"##).unwrap();
        std::fs::write(
            &connector_file,
            serde_json::to_vec(
                &json!({"ok":true,"render":{"outputPath":render},"cutPlanPath":plan}),
            )
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            &cli,
            format!("#!/bin/sh\ncat '{}'\n", connector_file.display()),
        )
        .unwrap();
        let mut permissions = std::fs::metadata(&cli).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&cli, permissions).unwrap();
        let _cli_env = MotionEnvRestore::set("SHELLX_MOTION_CLI", &cli);
        let _templates_env = MotionEnvRestore::set("SHELLX_MOTION_TEMPLATE_ROOT", &templates);

        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name":"locked-motion-wrapper","dir":root.path().join("locked-motion-wrapper.cutproj")}),
            test_actor(),
        )
        .await;
        assert!(created.ok, "{verb}: project fixture: {:?}", created.error);
        let added = dispatch(
            &state,
            "edit.add_track",
            json!({"kind":"video","id":"title1"}),
            test_actor(),
        )
        .await;
        assert!(added.ok, "{verb}: title fixture: {:?}", added.error);
        let locked = dispatch(
            &state,
            "edit.track_lock",
            json!({"track":"title1","on":true}),
            test_actor(),
        )
        .await;
        assert!(locked.ok, "{verb}: lock fixture: {:?}", locked.error);
        let args = if verb == "motion.template_to_cut" {
            json!({"template":"editable-lower-third","policy":"insert","checkpoint":false})
        } else {
            json!({"policy":"insert","checkpoint":false,"script":{"schema":"shellx-motion/scripted-video@1","id":"fixture","frames":[]}})
        };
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
        let refused = dispatch(&state, verb, args.clone(), test_actor()).await;
        assert!(!refused.ok, "{verb} inserted onto locked title1");
        let error = refused.error.expect("Motion wrapper lock refusal");
        assert_eq!(error.code, error_codes::CONFLICT, "{verb}: {error:?}");
        assert!(
            error.cause.contains("title1") && error.cause.contains("locked"),
            "{verb}: {error:?}"
        );
        let action = error.suggested_action.as_deref().unwrap_or_default();
        assert!(
            action.contains("edit.track_lock") && action.contains("title1"),
            "{verb}: {action}"
        );
        let after = {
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
        assert_eq!(before, after, "{verb}: changed locked title content");
        let unlocked = dispatch(
            &state,
            "edit.track_lock",
            json!({"track":"title1","on":false}),
            test_actor(),
        )
        .await;
        assert!(unlocked.ok, "{verb}: unlock fixture: {:?}", unlocked.error);
        let applied = dispatch(&state, verb, args, test_actor()).await;
        assert!(applied.ok, "{verb}: unlocked insert: {:?}", applied.error);
    }
}

#[tokio::test]
async fn otio_locked_empty_track_cannot_be_unlocked_by_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"otio-empty","dir":root.path().join("otio-empty.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "{:?}", locked.error);
    let otio = root.path().join("replacement.otio");
    std::fs::write(
        &otio,
        serde_json::to_vec(&json!({
            "OTIO_SCHEMA":"Timeline.1", "name":"Replacement",
            "global_start_time":{"OTIO_SCHEMA":"RationalTime.1","rate":30.0,"value":0},
            "tracks":{"OTIO_SCHEMA":"Stack.1","children":[
                {"OTIO_SCHEMA":"Track.1","name":"v1","kind":"Video","children":[]},
                {"OTIO_SCHEMA":"Track.1","name":"other","kind":"Video","children":[{
                    "OTIO_SCHEMA":"Gap.1", "source_range":{"OTIO_SCHEMA":"TimeRange.1",
                        "start_time":{"OTIO_SCHEMA":"RationalTime.1","rate":30.0,"value":0},
                        "duration":{"OTIO_SCHEMA":"RationalTime.1","rate":30.0,"value":30}}
                }]}
            ]}
        }))
        .unwrap(),
    )
    .unwrap();
    let preview = dispatch(
        &state,
        "import.otio",
        json!({"path":otio,"mode":"preview"}),
        test_actor(),
    )
    .await;
    assert!(preview.ok, "{:?}", preview.error);
    let hash = preview.result.unwrap()["source_hash"].clone();
    let before = serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap();
    let result = dispatch(
        &state,
        "import.otio",
        json!({"path":otio,"mode":"replace","expected_hash":hash}),
        test_actor(),
    )
    .await;
    let error = result.error.expect("locked empty track must stay locked");
    assert_eq!(error.code, error_codes::CONFLICT, "{error:?}");
    assert!(error.cause.contains("v1"));
    assert_eq!(
        before,
        serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap()
    );
}
