//! Generated plans must leave a locked title track's content alone.
use super::*;

struct AdapterEnvRestore {
    key: &'static str,
    old: Option<std::ffi::OsString>,
}

impl AdapterEnvRestore {
    fn set(key: &'static str, value: &std::path::Path) -> Self {
        let old = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, old }
    }
}

impl Drop for AdapterEnvRestore {
    fn drop(&mut self) {
        match self.old.take() {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

fn write_adapter(root: &std::path::Path, envelope: &Value) -> std::path::PathBuf {
    let script = root.join("generate-adapter.py");
    let output = serde_json::to_string(&envelope.to_string()).unwrap();
    std::fs::write(
        &script,
        format!("import sys\nsys.stdin.read()\nprint({output})\n"),
    )
    .unwrap();
    script
}

async fn title_project(root: &std::path::Path) -> AppState {
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"locked-generated","dir":root.join("locked-generated.cutproj")}),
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
    state
}

async fn title_clips(state: &AppState) -> Vec<u8> {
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
}

#[tokio::test]
async fn generated_insert_keeps_locked_refusal_and_works_after_unlock() {
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();
    for (verb, key, envelope, args) in [
        (
            "generate.from_prompt",
            "CUTD_GENERATE_PROMPT_ADAPTER",
            json!({
                "schema":"shellx-cut/generate-plan/1",
                "status":"completed",
                "backend":{"provider":"fixture"},
                "plan":{"template_id":"builtin.lower-third.clean","params":{"name":"A"}},
                "warnings":[]
            }),
            json!({"prompt":"Put A on the picture","policy":"insert","agent":"auto"}),
        ),
        (
            "generate.storyboard",
            "CUTD_GENERATE_STORYBOARD_ADAPTER",
            json!({
                "schema":"shellx-cut/generate-storyboard-result/1",
                "status":"completed",
                "backend":{"provider":"fixture"},
                "questions":[],
                "warnings":[],
                "storyboard":{
                    "schema":"shellx-cut/generate-storyboard/1",
                    "storyboard_id":"locked-title",
                    "mode":"quick_prompt",
                    "status":"valid",
                    "scenes":[{
                        "scene_id":"one","index":1,"role":"lower-third",
                        "source":"generate_template",
                        "template_id":"builtin.lower-third.clean",
                        "range_ms":[0,1000],
                        "params":{"name":"A","duration_ms":1000}
                    }]
                }
            }),
            json!({"input":"Show A as a lower third","mode":"quick_prompt","policy":"insert","agent":"auto"}),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(root.path(), &envelope);
        let _adapter = AdapterEnvRestore::set(key, &adapter);
        let state = title_project(root.path()).await;
        let before = title_clips(&state).await;
        let result = dispatch(&state, verb, args.clone(), test_actor()).await;
        // These wrappers currently report nested insert failures in their
        // result rather than returning an error envelope. Keep that contract
        // visible until the caller-facing refusal is repaired deliberately.
        assert!(
            result.ok,
            "{verb}: unexpected outer refusal: {:?}",
            result.error
        );
        let body = result.result.expect("Generate result");
        assert_eq!(body["status"], "error", "{verb}: {body}");
        let reason = body["reason"].as_str().unwrap_or_default();
        assert!(reason.contains("Track is locked"), "{verb}: {body}");
        assert_eq!(body["code"], "conflict", "{verb}: {body}");
        assert!(
            body["cause"].as_str().unwrap_or("").contains("title1"),
            "{verb}: {body}"
        );
        assert!(
            body["suggested_action"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .contains("track_lock"),
            "{verb}: {body}"
        );
        assert_eq!(
            title_clips(&state).await,
            before,
            "{verb}: changed locked title clips"
        );

        let unlocked = dispatch(
            &state,
            "edit.track_lock",
            json!({"track":"title1","on":false}),
            test_actor(),
        )
        .await;
        assert!(unlocked.ok, "{verb}: unlock fixture: {:?}", unlocked.error);
        let applied = dispatch(&state, verb, args, test_actor()).await;
        assert!(
            applied.ok,
            "{verb}: unlocked wrapper error: {:?}",
            applied.error
        );
        let body = applied.result.expect("Generate unlocked result");
        assert_eq!(body["status"], "completed", "{verb}: {body}");
        assert_ne!(
            title_clips(&state).await,
            before,
            "{verb}: no title was placed"
        );
    }
}

#[tokio::test]
async fn prompt_preview_keeps_output_refusal() {
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();
    let root = tempfile::tempdir().unwrap();
    let adapter = write_adapter(
        root.path(),
        &json!({
            "schema":"shellx-cut/generate-plan/1",
            "status":"completed",
            "backend":{"provider":"fixture"},
            "plan":{"template_id":"builtin.lower-third.clean","params":{"name":"A"}},
            "warnings":[]
        }),
    );
    let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_PROMPT_ADAPTER", &adapter);
    let state = AppState::new();
    let dir = root.path().join("preview.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"preview","dir":dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let frames = dir.join("frames");
    if frames.is_dir() {
        std::fs::remove_dir_all(&frames).unwrap();
    }
    std::fs::write(&frames, b"not a folder").unwrap();
    let inner = dispatch(&state, "generate.preview", json!({"id":"builtin.lower-third.clean", "params":{"name":"A"}, "width":1280, "height":720, "frame_ms":0}), test_actor()).await;
    assert!(!inner.ok, "preview fixture must refuse");
    let inner = inner.error.unwrap();
    let reply = dispatch(
        &state,
        "generate.from_prompt",
        json!({"prompt":"Show A", "policy":"preview", "agent":"auto"}),
        test_actor(),
    )
    .await;
    assert!(reply.ok, "{:?}", reply.error);
    let body = reply.result.unwrap();
    assert_eq!(body["status"], "error", "{body}");
    assert_eq!(body["code"], inner.code, "{body}");
    assert_eq!(body["cause"], inner.cause, "{body}");
    assert_eq!(
        body["suggested_action"],
        json!(inner.suggested_action),
        "{body}"
    );
}
