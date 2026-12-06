//! Adapter validation and delegated param errors never expose raw adapter strings.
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

fn write_adapter(root: &std::path::Path, name: &str, envelope: &Value) -> std::path::PathBuf {
    let script = root.join(name);
    let output = serde_json::to_string(&envelope.to_string()).unwrap();
    std::fs::write(
        &script,
        format!("import sys\nsys.stdin.read()\nprint({output})\n"),
    )
    .unwrap();
    script
}

fn assert_no_markers(label: &str, value: &Value, markers: &[&str]) {
    let text = serde_json::to_string(value).unwrap();
    for marker in markers {
        assert!(
            !text.contains(marker),
            "{label} leaked marker '{marker}': {text}"
        );
    }
}

#[tokio::test]
async fn generate_from_prompt_validation_drops_adapter_markers() {
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();

    let markers = [
        "/private/prompt/secret",
        r"C:\private\prompt\secret",
        "STDERR_MARKER",
        "<img src=x onerror=alert(1)>",
        "relative/prompt_notes.txt",
        "custom.unknown.prompt_tpl",
    ];
    let dirty_tpl = format!(
        "custom.unknown.prompt_tpl {} {} {} {} {}",
        markers[0], markers[1], markers[2], markers[3], markers[4]
    );
    let dirty_param = format!(
        "relative/prompt_notes.txt {} {} {} {}",
        markers[0], markers[1], markers[2], markers[3]
    );

    for (case_name, plan, template_hint) in [
        (
            "unknown_template",
            json!({
                "template_id": dirty_tpl,
                "params": {}
            }),
            Some("builtin.lower-third.clean"),
        ),
        (
            "unknown_param",
            json!({
                "template_id": "builtin.lower-third.clean",
                "params": {
                    "name": "Ada",
                    dirty_param: "val"
                }
            }),
            None,
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(
            root.path(),
            "prompt-adapter.py",
            &json!({
                "schema": "shellx-cut/generate-plan/1",
                "status": "completed",
                "backend": {"provider": "fixture"},
                "plan": plan,
                "warnings": []
            }),
        );
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_PROMPT_ADAPTER", &adapter);
        let state = AppState::new();
        let mut args = json!({"prompt": "Make a title", "policy": "plan", "agent": "auto"});
        if let Some(hint) = template_hint {
            args["template_id"] = json!(hint);
        }
        let reply = dispatch(&state, "generate.from_prompt", args, test_actor()).await;
        assert!(reply.ok, "{case_name}: {:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], "error", "{case_name}: {body}");
        assert_eq!(
            body["validation"]["ok"],
            json!(false),
            "{case_name}: {body}"
        );
        assert_no_markers(case_name, &body["validation"], &markers);
        assert_no_markers(case_name, &body["reason"], &markers);
    }
}

#[tokio::test]
async fn generate_storyboard_validation_and_scene_param_failures_drop_adapter_markers() {
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();

    let markers = [
        "/private/sb/secret",
        r"C:\private\sb\secret",
        "STDERR_MARKER",
        "<img src=x onerror=alert(1)>",
        "relative/sb_notes.txt",
        "secret_notes.txt",
        "custom.unknown.sb_tpl",
    ];
    let dirty_source = format!(
        "bad-source {} {} {} {} {}",
        markers[0], markers[1], markers[2], markers[3], markers[4]
    );
    let dirty_tpl = format!(
        "custom.unknown.sb_tpl {} {} {} {} {}",
        markers[0], markers[1], markers[2], markers[3], markers[4]
    );

    // 1. Plan validation: unsupported source and unknown template_id.
    {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(
            root.path(),
            "sb-validation-adapter.py",
            &json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "completed",
                "backend": {"provider": "fixture"},
                "questions": [],
                "warnings": [],
                "storyboard": {
                    "schema": "shellx-cut/generate-storyboard/1",
                    "storyboard_id": "sb-invalid",
                    "mode": "quick_prompt",
                    "status": "valid",
                    "scenes": [
                        {
                            "scene_id": "s1",
                            "index": 1,
                            "role": "title",
                            "source": dirty_source,
                            "range_ms": [0, 2000]
                        },
                        {
                            "scene_id": "s2",
                            "index": 2,
                            "role": "lower-third",
                            "source": "generate_template",
                            "template_id": dirty_tpl,
                            "range_ms": [2000, 4000]
                        }
                    ]
                }
            }),
        );
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter);
        let state = AppState::new();
        let reply = dispatch(
            &state,
            "generate.storyboard",
            json!({"input": "Launch video", "mode": "quick_prompt", "policy": "plan"}),
            test_actor(),
        )
        .await;
        assert!(reply.ok, "{:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], "error", "{body}");
        assert_eq!(body["validation"]["ok"], json!(false), "{body}");
        let errors = serde_json::to_string(&body["validation"]["errors"]).unwrap();
        assert!(errors.contains("scene[0]"), "{errors}");
        assert!(errors.contains("scene[1]"), "{errors}");
        assert_no_markers("storyboard_validation", &body["validation"], &markers);
        assert_no_markers("storyboard_validation_reason", &body["reason"], &markers);
    }

    // 2. Preview & insert with valid template_id but unknown scene params (relative filename & diagnostic).
    for policy in ["preview", "insert"] {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(
            root.path(),
            "sb-param-adapter.py",
            &json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "completed",
                "backend": {"provider": "fixture"},
                "questions": [],
                "warnings": [],
                "storyboard": {
                    "schema": "shellx-cut/generate-storyboard/1",
                    "storyboard_id": "sb-bad-param",
                    "mode": "quick_prompt",
                    "status": "valid",
                    "scenes": [
                        {
                            "scene_id": "s1",
                            "index": 1,
                            "role": "lower-third",
                            "source": "generate_template",
                            "template_id": "builtin.lower-third.clean",
                            "range_ms": [0, 3000],
                            "params": {
                                "name": "Ada",
                                "secret_notes.txt": "leak",
                                "STDERR_MARKER": "1"
                            }
                        }
                    ]
                }
            }),
        );
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter);
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name": "sb-param", "dir": root.path().join("sb-param.cutproj")}),
            test_actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let reply = dispatch(
            &state,
            "generate.storyboard",
            json!({"input": "Launch video", "mode": "quick_prompt", "policy": policy}),
            test_actor(),
        )
        .await;
        assert!(reply.ok, "{policy}: {:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], "error", "{policy}: {body}");
        assert!(
            body["reason"].as_str().unwrap_or("").contains("scene 1 "),
            "{policy}: {body}"
        );
        assert_no_markers(
            policy,
            &json!({
                "reason": body["reason"],
                "cause": body["cause"],
                "suggested_action": body["suggested_action"],
                "insert_reason": body.pointer("/insert/reason"),
            }),
            &markers,
        );
    }
}

#[tokio::test]
async fn generate_from_prompt_projects_backend_and_plan_and_drops_raw_plan_on_validation_error() {
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();

    let markers = [
        "STDERR_MARKER",
        "/private/motion/secret",
        "OS error secret",
        "sha256:STDERR_MARKER",
        "extra_diag",
    ];
    let dirty_path = "STDERR_MARKER /private/motion/secret";

    // 1. Valid completed plan: backend and plan keep known schema fields (including intended title/rationale) and drop extras.
    {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(
            root.path(),
            "prompt-valid-extra.py",
            &json!({
                "schema": "shellx-cut/generate-plan/1",
                "status": "completed",
                "backend": {
                    "provider": "fixture",
                    "model": "fixture/prompt-v1",
                    "version": "1.2.3",
                    "diagnostic": dirty_path,
                    "extra_diag": "OS error secret",
                },
                "plan": {
                    "template_id": "builtin.lower-third.clean",
                    "params": {"name": "Ada Title"},
                    "at_ms": 500,
                    "rationale": "Introduce Ada clearly",
                    "confidence": 0.9,
                    "diagnostic": dirty_path,
                    "extra_diag": "sha256:STDERR_MARKER",
                },
                "warnings": [],
            }),
        );
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_PROMPT_ADAPTER", &adapter);
        let state = AppState::new();
        let reply = dispatch(
            &state,
            "generate.from_prompt",
            json!({"prompt": "Make a title for Ada", "policy": "plan", "agent": "auto"}),
            test_actor(),
        )
        .await;
        assert!(reply.ok, "{:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], "completed", "{body}");
        assert_eq!(body["backend"]["provider"], "fixture");
        assert_eq!(body["backend"]["model"], "fixture/prompt-v1");
        assert_eq!(body["backend"]["version"], "1.2.3");
        assert!(body["backend"].get("diagnostic").is_none(), "{body}");
        assert_eq!(body["plan"]["template_id"], "builtin.lower-third.clean");
        assert_eq!(body["plan"]["params"]["name"], "Ada Title");
        assert_eq!(body["plan"]["rationale"], "Introduce Ada clearly");
        assert!(body["plan"].get("diagnostic").is_none(), "{body}");
        assert_no_markers("prompt_valid_full_reply", &body, &markers);
    }

    // 2. Validation error: raw plan MUST NOT be returned, and backend diagnostic is dropped.
    {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(
            root.path(),
            "prompt-invalid-extra.py",
            &json!({
                "schema": "shellx-cut/generate-plan/1",
                "status": "completed",
                "backend": {
                    "provider": "fixture",
                    "diagnostic": dirty_path,
                },
                "plan": {
                    "template_id": "unknown.template",
                    "params": {"bad": "OS error secret"},
                    "diagnostic": dirty_path,
                    "extra_diag": "sha256:STDERR_MARKER",
                },
                "warnings": [],
            }),
        );
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_PROMPT_ADAPTER", &adapter);
        let state = AppState::new();
        let reply = dispatch(
            &state,
            "generate.from_prompt",
            json!({"prompt": "Make a title", "policy": "plan", "agent": "auto"}),
            test_actor(),
        )
        .await;
        assert!(reply.ok, "{:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], "error", "{body}");
        assert!(
            body["plan"].is_null(),
            "raw plan leaked on validation error: {body}"
        );
        assert_no_markers("prompt_invalid_full_reply", &body, &markers);
    }

    // 3. Non-completed status (not_run / error): backend diagnostic is dropped.
    {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(
            root.path(),
            "prompt-error-backend.py",
            &json!({
                "schema": "shellx-cut/generate-plan/1",
                "status": "error",
                "backend": {
                    "provider": "fixture",
                    "diagnostic": dirty_path,
                    "extra_diag": "OS error secret",
                },
                "reason": dirty_path,
                "warnings": [],
            }),
        );
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_PROMPT_ADAPTER", &adapter);
        let state = AppState::new();
        let reply = dispatch(
            &state,
            "generate.from_prompt",
            json!({"prompt": "Make a title", "policy": "plan", "agent": "auto"}),
            test_actor(),
        )
        .await;
        assert!(reply.ok, "{:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], "error", "{body}");
        assert_no_markers("prompt_error_full_reply", &body, &markers);
    }
}

#[tokio::test]
async fn generate_storyboard_projects_backend_and_storyboard_and_drops_raw_on_validation_error() {
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();

    let markers = [
        "STDERR_MARKER",
        "/private/motion/secret",
        "OS error secret",
        "sha256:STDERR_MARKER",
        "extra_diag",
    ];
    let dirty_path = "STDERR_MARKER /private/motion/secret";

    // 1. Valid completed storyboard: intended screen_text/narration/query stay, unknown keys drop.
    {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(
            root.path(),
            "sb-valid-extra.py",
            &json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "completed",
                "backend": {
                    "provider": "fixture",
                    "model": "fixture/sb-v1",
                    "diagnostic": dirty_path,
                    "extra_diag": "OS error secret",
                },
                "questions": [],
                "warnings": [],
                "storyboard": {
                    "schema": "shellx-cut/generate-storyboard/1",
                    "storyboard_id": "sb-valid",
                    "mode": "quick_prompt",
                    "status": "valid",
                    "diagnostic": dirty_path,
                    "extra_diag": "sha256:STDERR_MARKER",
                    "brief_meta": {
                        "stated": ["duration"],
                        "inferred": ["tone"],
                        "missing": [],
                        "diagnostic": dirty_path,
                    },
                    "missing_assets": [],
                    "validation": {
                        "missing_inputs": [],
                        "diagnostic": "OS error secret",
                    },
                    "scenes": [{
                        "scene_id": "s1",
                        "index": 1,
                        "role": "title",
                        "source": "generate_template",
                        "template_id": "builtin.lower-third.clean",
                        "range_ms": [0, 2000],
                        "params": {
                            "name": "Launch Intro",
                            "extra_diag": dirty_path,
                        },
                        "screen_text": "Welcome to Cut",
                        "narration": "Opening line",
                        "diagnostic": "OS error secret",
                    }],
                },
            }),
        );
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter);
        let state = AppState::new();
        let reply = dispatch(
            &state,
            "generate.storyboard",
            json!({"input": "Launch video", "mode": "quick_prompt", "policy": "plan"}),
            test_actor(),
        )
        .await;
        assert!(reply.ok, "{:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], "completed", "{body}");
        assert_eq!(body["backend"]["provider"], "fixture");
        assert_eq!(body["backend"]["model"], "fixture/sb-v1");
        assert_eq!(
            body["storyboard"]["scenes"][0]["screen_text"],
            "Welcome to Cut"
        );
        assert_eq!(body["storyboard"]["scenes"][0]["narration"], "Opening line");
        assert_eq!(
            body["storyboard"]["scenes"][0]["params"]["name"],
            "Launch Intro"
        );
        assert_no_markers("sb_valid_full_reply", &body, &markers);
    }

    // 2. Validation error: raw storyboard MUST NOT be returned, and backend diagnostic is dropped.
    {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(
            root.path(),
            "sb-invalid-extra.py",
            &json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "completed",
                "backend": {
                    "provider": "fixture",
                    "diagnostic": dirty_path,
                },
                "questions": [],
                "warnings": [],
                "storyboard": {
                    "schema": "shellx-cut/generate-storyboard/1",
                    "storyboard_id": "sb-bad",
                    "mode": "quick_prompt",
                    "status": "valid",
                    "diagnostic": dirty_path,
                    "scenes": [{
                        "scene_id": "s1",
                        "index": 1,
                        "role": "title",
                        "source": "bad-source",
                        "range_ms": [0, 2000],
                        "screen_text": dirty_path,
                        "extra_diag": "OS error secret",
                    }],
                },
            }),
        );
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter);
        let state = AppState::new();
        let reply = dispatch(
            &state,
            "generate.storyboard",
            json!({"input": "Launch video", "mode": "quick_prompt", "policy": "plan"}),
            test_actor(),
        )
        .await;
        assert!(reply.ok, "{:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], "error", "{body}");
        assert!(
            body["storyboard"].is_null(),
            "raw storyboard leaked on validation error: {body}"
        );
        assert_no_markers("sb_invalid_full_reply", &body, &markers);
    }
}

#[tokio::test]
async fn generate_storyboard_drops_unknown_question_field_markers_in_all_branches() {
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();

    let markers = [
        "STDERR_MARKER",
        "/private/motion/secret",
        r"C:\private\motion\secret",
        "OS error secret",
        "extra_diag",
    ];
    let dirty_field = r"STDERR_MARKER /private/motion/secret C:\private\motion\secret";
    let dirty_question = json!([{
        "id": dirty_field,
        "field": dirty_field,
        "prompt": format!("Question prompt with {dirty_field}"),
        "choices": ["team", dirty_field],
    }]);
    let valid_storyboard = json!({
        "schema": "shellx-cut/generate-storyboard/1",
        "storyboard_id": "sb-q",
        "mode": "director_brief",
        "status": "needs_input",
        "scenes": [],
        "brief_meta": {"stated": [], "inferred": [], "missing": ["audience"]},
        "missing_assets": [],
        "validation": {"missing_inputs": ["audience"]},
    });
    let invalid_storyboard = json!({
        "schema": "shellx-cut/generate-storyboard/0",
        "storyboard_id": "sb-bad",
        "mode": "director_brief",
        "status": "needs_input",
        "scenes": [],
    });

    let cases = [
        (
            "error_status",
            json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "error",
                "reason": dirty_field,
                "questions": dirty_question,
                "warnings": [],
            }),
            "error",
        ),
        (
            "not_run_status",
            json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "not_run",
                "reason": dirty_field,
                "questions": dirty_question,
                "warnings": [],
            }),
            "not_run",
        ),
        (
            "invalid_envelope_schema",
            json!({
                "schema": "shellx-cut/wrong-schema/1",
                "status": "needs_input",
                "storyboard": valid_storyboard,
                "questions": dirty_question,
                "warnings": [],
            }),
            "error",
        ),
        (
            "validation_failure",
            json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "needs_input",
                "storyboard": invalid_storyboard,
                "questions": dirty_question,
                "warnings": [],
            }),
            "error",
        ),
        (
            "needs_input_unknown_field",
            json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "needs_input",
                "storyboard": valid_storyboard,
                "questions": dirty_question,
                "warnings": [],
            }),
            "error",
        ),
    ];

    for (name, envelope, expected_status) in cases {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(root.path(), "sb-q.py", &envelope);
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter);
        let state = AppState::new();
        let reply = dispatch(
            &state,
            "generate.storyboard",
            json!({"input": "Launch video", "mode": "director_brief", "policy": "plan"}),
            test_actor(),
        )
        .await;
        assert!(reply.ok, "{name}: {:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], expected_status, "{name}: {body}");
        assert_eq!(body["questions"], json!([]), "{name}: {body}");
        assert_no_markers(name, &body, &markers);
    }

    // Valid known brief field preserves id, field, prompt, and choices.
    let root = tempfile::tempdir().unwrap();
    let adapter = write_adapter(
        root.path(),
        "sb-q-valid.py",
        &json!({
            "schema": "shellx-cut/generate-storyboard-result/1",
            "status": "needs_input",
            "storyboard": valid_storyboard,
            "questions": [{
                "id": "audience",
                "field": "audience",
                "prompt": "Who is this video for?",
                "choices": ["customers", "team"],
            }],
            "warnings": [],
        }),
    );
    let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter);
    let state = AppState::new();
    let reply = dispatch(
        &state,
        "generate.storyboard",
        json!({"input": "Launch video", "mode": "director_brief", "policy": "plan"}),
        test_actor(),
    )
    .await;
    assert!(reply.ok, "{:?}", reply.error);
    let body = reply.result.unwrap();
    assert_eq!(body["status"], "needs_input", "{body}");
    assert_eq!(
        body["questions"],
        json!([{
            "id": "audience",
            "field": "audience",
            "prompt": "Who is this video for?",
            "choices": ["customers", "team"],
        }])
    );
}

#[tokio::test]
async fn generate_storyboard_drops_rejected_missing_inputs_and_brief_meta_markers() {
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();

    let markers = [
        "STDERR_MARKER",
        "/private/sb/secret",
        r"C:\private\sb\secret",
        "OS error secret",
        "extra_diag",
    ];
    let dirty_val = r"STDERR_MARKER /private/sb/secret C:\private\sb\secret OS error secret";

    for (name, storyboard) in [
        (
            "invalid_schema_with_dirty_metadata",
            json!({
                "schema": "shellx-cut/generate-storyboard/0",
                "storyboard_id": "sb-bad-schema",
                "mode": "quick_prompt",
                "status": "valid",
                "brief_meta": {
                    "stated": [dirty_val, "purpose"],
                    "inferred": [dirty_val, "tone"],
                    "missing": [dirty_val, "audience"],
                },
                "validation": {
                    "missing_inputs": [dirty_val, "audience"],
                },
                "scenes": [],
            }),
        ),
        (
            "invalid_scene_with_dirty_metadata",
            json!({
                "schema": "shellx-cut/generate-storyboard/1",
                "storyboard_id": "sb-bad-scene",
                "mode": "quick_prompt",
                "status": "valid",
                "brief_meta": {
                    "stated": [dirty_val],
                    "inferred": ["extra_diag"],
                    "missing": [dirty_val],
                },
                "validation": {
                    "missing_inputs": [dirty_val],
                },
                "scenes": [{
                    "scene_id": "s1",
                    "index": 1,
                    "role": "title",
                    "source": "bad-source",
                    "range_ms": [0, 2000],
                }],
            }),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let adapter = write_adapter(
            root.path(),
            "sb-meta-bad.py",
            &json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "completed",
                "backend": {"provider": "fixture"},
                "questions": [],
                "warnings": [],
                "storyboard": storyboard,
            }),
        );
        let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter);
        let state = AppState::new();
        let reply = dispatch(
            &state,
            "generate.storyboard",
            json!({"input": "Launch video", "mode": "quick_prompt", "policy": "plan"}),
            test_actor(),
        )
        .await;
        assert!(reply.ok, "{name}: {:?}", reply.error);
        let body = reply.result.unwrap();
        assert_eq!(body["status"], "error", "{name}: {body}");
        assert!(body["storyboard"].is_null(), "{name}: {body}");
        assert_eq!(
            body["validation"]["missing_inputs"],
            json!([]),
            "{name}: {body}"
        );
        assert_eq!(
            body["evidence"]["brief_fields"],
            json!({"stated": [], "inferred": [], "missing": []}),
            "{name}: {body}"
        );
        assert_no_markers(name, &body, &markers);
    }

    // Valid storyboard filters brief_meta and missing_inputs to Cut's known brief fields only.
    let root = tempfile::tempdir().unwrap();
    let adapter = write_adapter(
        root.path(),
        "sb-meta-valid.py",
        &json!({
            "schema": "shellx-cut/generate-storyboard-result/1",
            "status": "completed",
            "backend": {"provider": "fixture"},
            "questions": [],
            "warnings": [],
            "storyboard": {
                "schema": "shellx-cut/generate-storyboard/1",
                "storyboard_id": "sb-valid-meta",
                "mode": "quick_prompt",
                "status": "valid",
                "brief_meta": {
                    "stated": ["purpose", dirty_val],
                    "inferred": ["tone", "extra_diag"],
                    "missing": ["audience", dirty_val],
                },
                "missing_assets": [],
                "validation": {
                    "missing_inputs": ["audience", dirty_val],
                },
                "scenes": [{
                    "scene_id": "s1",
                    "index": 1,
                    "role": "title",
                    "source": "generate_template",
                    "template_id": "builtin.lower-third.clean",
                    "range_ms": [0, 2000],
                    "params": {"name": "Launch"},
                }],
            },
        }),
    );
    let _adapter = AdapterEnvRestore::set("CUTD_GENERATE_STORYBOARD_ADAPTER", &adapter);
    let state = AppState::new();
    let reply = dispatch(
        &state,
        "generate.storyboard",
        json!({"input": "Launch video", "mode": "quick_prompt", "policy": "plan"}),
        test_actor(),
    )
    .await;
    assert!(reply.ok, "{:?}", reply.error);
    let body = reply.result.unwrap();
    assert_eq!(body["status"], "completed", "{body}");
    assert_eq!(body["validation"]["missing_inputs"], json!(["audience"]));
    assert_eq!(
        body["evidence"]["brief_fields"],
        json!({"stated": ["purpose"], "inferred": ["tone"], "missing": ["audience"]})
    );
    assert_eq!(
        body["storyboard"]["brief_meta"],
        json!({"stated": ["purpose"], "inferred": ["tone"], "missing": ["audience"]})
    );
    assert_eq!(
        body["storyboard"]["validation"]["missing_inputs"],
        json!(["audience"])
    );
    assert_no_markers("valid_meta_filtered", &body, &markers);
}
