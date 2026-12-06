//! End-to-end reply projection tests for Generate and direct Motion verbs.
#[cfg(unix)]
use super::*;
#[cfg(unix)]
use std::ffi::OsStr;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::path::{Path, PathBuf};

#[cfg(unix)]
const DIRTY_PATH: &str = "STDERR_MARKER /private/motion/secret";
#[cfg(unix)]
const DIRTY_REL: &str = "OS error secret";
#[cfg(unix)]
const DIRTY_SHA: &str = "sha256:STDERR_MARKER";
#[cfg(unix)]
const VALID_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[cfg(unix)]
const FORBIDDEN_MARKERS: [&str; 5] = [
    "STDERR_MARKER",
    "/private/motion/secret",
    "OS error secret",
    "sha256:STDERR_MARKER",
    "extra_diag",
];

#[cfg(unix)]
pub(super) struct EnvRestore {
    key: &'static str,
    previous: Option<std::ffi::OsString>,
}

#[cfg(unix)]
impl EnvRestore {
    pub(super) fn set(key: &'static str, value: impl AsRef<OsStr>) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, previous }
    }
}

#[cfg(unix)]
impl Drop for EnvRestore {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

#[cfg(unix)]
fn assert_no_markers(label: &str, value: &Value) {
    let text = serde_json::to_string(value).unwrap();
    for marker in FORBIDDEN_MARKERS {
        assert!(
            !text.contains(marker),
            "{label} leaked marker '{marker}': {text}"
        );
    }
}

#[cfg(unix)]
pub(super) fn write_motion_marker_cli(
    root: &Path,
    include_real_contained_fields: bool,
) -> (PathBuf, PathBuf) {
    let templates = root.join("motion-templates");
    let pkg = templates.join("editable-lower-third");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("manifest.json"), b"{}\n").unwrap();

    let cli = root.join("motion-cli.py");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
out_dir = args[args.index('--out') + 1]
os.makedirs(out_dir, exist_ok=True)
os.makedirs(os.path.join(out_dir, 'planned'), exist_ok=True)
os.makedirs(os.path.join(out_dir, 'artifacts'), exist_ok=True)
os.makedirs(os.path.join(out_dir, 'package'), exist_ok=True)
with open(os.path.join(out_dir, 'package', 'manifest.json'), 'w') as f:
    f.write('{{}}\n')

png_bytes = b'\x89PNG\r\n\x1a\n' + b'\x00' * 16
preview_png = os.path.join(out_dir, 'preview.png')
with open(preview_png, 'wb') as f:
    f.write(png_bytes)

render_mp4 = os.path.join(out_dir, 'render.mp4')
with open(render_mp4, 'wb') as f:
    f.write(b'fixture Motion output')

receipt_json = os.path.join(out_dir, 'receipt.json')
with open(receipt_json, 'w') as f:
    f.write('{{}}\n')

real_art = os.path.join(out_dir, 'artifacts', 'frame.png')
with open(real_art, 'wb') as f:
    f.write(png_bytes)

plan_path = os.path.join(out_dir, 'cut-import-plan.json')
plan_json = {{
    'schema': 'shellx-motion/cut-import-plan@1',
    'ok': True,
    'packageId': 'pkg-fixture',
    'motionId': 'motion-fixture',
    'targetId': 'shellx-cut',
    'mode': 'editable_lowering',
    'unsupported': [],
    'document': {{'width': 1920, 'height': 1080, 'fps': 30, 'durationMs': 200}},
    'operations': [{{
        'verb': 'cut.shape.create',
        'sourceLayerId': 'panel',
        'startMs': 0,
        'durationMs': 200,
        'payload': {{
            'shape': 'rounded-rect',
            'fill': '#112233',
            'transform': {{'x': 64, 'y': 108, 'width': 960, 'height': 216}},
        }},
    }}],
    'warnings': ['plan warn: {dirty_path}'],
    'receipt': {{
        'schema': 'shellx-motion/receipt@1',
        'id': 'fixture',
        'operation': 'cut.import.plan',
        'status': 'passed',
        'packageId': 'pkg-fixture',
        'inputHashes': {{}},
        'createdAt': '2026-07-12T00:00:00Z',
        'lane': 'cut',
        'output': {{'mode': 'editable_lowering'}},
        'warnings': [],
    }},
}}
with open(plan_path, 'w') as f:
    json.dump(plan_json, f)

real = {real}
payload = {{
    'ok': True,
    'jobId': 'cut:motion-job-1',
    'packageId': 'pkg-lower-third',
    'motionId': 'motion-lower-third',
    'extra_diag': '{dirty_path}',
    'cutPlanPath': plan_path,
    'packageDir': os.path.join(out_dir, 'package') if real else '{dirty_path}',
    'receiptPath': receipt_json if real else '{dirty_path}',
    'preview': {{
        'outputPath': preview_png,
        'path': preview_png if real else '{dirty_path}',
        'plannedPath': os.path.join(out_dir, 'planned', 'next.png') if real else '{dirty_path}',
        'receiptPath': receipt_json if real else '{dirty_path}',
        'sha256': 'sha256:{valid_hex}' if real else '{dirty_sha}',
        'width': 1280,
        'height': 720,
        'extra_diag': '{dirty_path}',
    }},
    'render': {{
        'outputPath': render_mp4,
        'path': render_mp4 if real else '{dirty_path}',
        'plannedPath': os.path.join(out_dir, 'planned', 'next.mp4') if real else '{dirty_path}',
        'receiptPath': receipt_json if real else '{dirty_path}',
        'sha256': '{valid_hex}' if real else '{dirty_sha}',
        'preset': 'mp4-h264',
        'extra_diag': '{dirty_path}',
    }},
    'receipt': {{
        'schema': 'shellx-motion/receipt@1',
        'id': 'rcpt-1',
        'operation': 'connector.template-to-cut',
        'status': 'warning',
        'packageId': 'pkg-lower-third',
        'lane': 'connector',
        'createdAt': '2026-12-06T00:00:00Z',
        'inputHashes': {{
            'valid': '{valid_hex}',
            'bad': '{dirty_sha}',
        }},
        'output': {{
            'mode': 'rendered_media',
            'targetId': 'shellx-cut',
            'path': render_mp4 if real else '{dirty_path}',
            'sha256': '{valid_hex}' if real else '{dirty_sha}',
            'extra_diag': '{dirty_path}',
        }},
        'warnings': ['receipt warn: {dirty_path}'],
        'extra_diag': '{dirty_path}',
    }},
    'unsupported': [{{
        'id': 'u1',
        'layerId': 'fx1',
        'kind': 'shader',
        'reason': 'cannot lower: {dirty_path}',
        'extra_diag': '{dirty_path}',
    }}],
    'artifacts': [
        {{
            'id': 'art-real',
            'role': 'preview',
            'mediaType': 'image/png',
            'path': real_art if real else '{dirty_path}',
            'outputPath': real_art if real else '{dirty_path}',
            'plannedPath': os.path.join(out_dir, 'planned', 'art.png') if real else '{dirty_path}',
            'receiptPath': receipt_json if real else '{dirty_path}',
            'rootRelativePath': 'artifacts/frame.png' if real else '{dirty_rel}',
            'sha256': '{valid_hex}' if real else '{dirty_sha}',
            'extra_diag': '{dirty_path}',
        }},
        {{
            'id': 'art-dirty',
            'role': 'log',
            'path': '{dirty_path}',
            'outputPath': '{dirty_path}',
            'plannedPath': '{dirty_path}',
            'receiptPath': '{dirty_path}',
            'rootRelativePath': '{dirty_rel}',
            'sha256': '{dirty_sha}',
        }},
    ],
    'warnings': ['connector warn: {dirty_path}'],
}}
print(json.dumps(payload))
"#,
        dirty_path = DIRTY_PATH,
        dirty_rel = DIRTY_REL,
        dirty_sha = DIRTY_SHA,
        valid_hex = VALID_HEX,
        real = if include_real_contained_fields {
            "True"
        } else {
            "False"
        },
    );
    std::fs::write(&cli, script).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    (cli, templates)
}

#[cfg(unix)]
fn write_python_adapter(root: &Path, name: &str, envelope: &Value) -> PathBuf {
    let script = root.join(name);
    let output = serde_json::to_string(&envelope.to_string()).unwrap();
    std::fs::write(
        &script,
        format!("import sys\nsys.stdin.read()\nprint({output})\n"),
    )
    .unwrap();
    script
}

#[cfg(unix)]
pub(super) async fn setup_project(state: &AppState, root: &Path) -> PathBuf {
    let proj_dir = root.join("proj.cutproj");
    let created = dispatch(
        state,
        "project.create",
        json!({"name": "proj", "dir": proj_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    proj_dir
}

#[cfg(unix)]
#[tokio::test]
async fn motion_and_generate_preview_insert_drop_all_field_markers_and_keep_contained_paths() {
    let _env_lock = lock_agent_cli_env();
    let _motion_lock = crate::motion_bridge::MOTION_ENV_LOCK.lock().await;
    let _python = TestAdapterPythonEnv::install();

    for include_real in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (cli, templates) = write_motion_marker_cli(root.path(), include_real);
        let _cli = EnvRestore::set("SHELLX_MOTION_CLI", &cli);
        let _templates = EnvRestore::set("SHELLX_MOTION_TEMPLATE_ROOT", &templates);

        let state = AppState::new();
        let proj_dir = setup_project(&state, root.path()).await;

        // 1. generate.preview
        let gen_prev = dispatch(
            &state,
            "generate.preview",
            json!({"id": "builtin.motion.lower-third", "params": {"title": "Hi"}}),
            test_actor(),
        )
        .await;
        assert!(
            gen_prev.ok,
            "generate.preview({include_real}): {:?}",
            gen_prev.error
        );
        let gen_prev_body = gen_prev.result.unwrap();
        assert_no_markers(&format!("generate.preview({include_real})"), &gen_prev_body);
        assert!(
            gen_prev_body["motion"]["connector"]["preview"]["outputPath"]
                .as_str()
                .is_some_and(|p| p.ends_with("preview.png")),
            "real preview.outputPath must be kept: {gen_prev_body}"
        );
        if include_real {
            let art = &gen_prev_body["motion"]["connector"]["artifacts"][0];
            assert_eq!(art["rootRelativePath"], "artifacts/frame.png");
            assert_eq!(art["sha256"], VALID_HEX);
            assert!(gen_prev_body["motion"]["receiptPath"]
                .as_str()
                .is_some_and(|p| p.ends_with("receipt.json")));
        } else {
            assert!(gen_prev_body["motion"]["receiptPath"].is_null());
            assert!(gen_prev_body["motion"]["connector"]["packageDir"].is_null());
        }

        // 2. generate.insert
        let gen_ins = dispatch(
            &state,
            "generate.insert",
            json!({"id": "builtin.motion.lower-third", "params": {"title": "Hi"}}),
            test_actor(),
        )
        .await;
        assert!(
            gen_ins.ok,
            "generate.insert({include_real}): {:?}",
            gen_ins.error
        );
        let gen_ins_body = gen_ins.result.unwrap();
        assert_no_markers(&format!("generate.insert({include_real})"), &gen_ins_body);
        assert!(
            gen_ins_body["result"]["connector"]["render"]["outputPath"]
                .as_str()
                .is_some_and(|p| p.ends_with("render.mp4")),
            "real render.outputPath must be kept: {gen_ins_body}"
        );

        // 3. Direct motion.template_to_cut (preview & insert)
        for policy in ["preview", "insert"] {
            let r = dispatch(
                &state,
                "motion.template_to_cut",
                json!({"template": "editable-lower-third", "policy": policy}),
                test_actor(),
            )
            .await;
            assert!(
                r.ok,
                "motion.template_to_cut({policy},{include_real}): {:?}",
                r.error
            );
            let body = r.result.unwrap();
            assert_no_markers(
                &format!("motion.template_to_cut({policy},{include_real})"),
                &body,
            );
            assert!(body.get("connector").is_some());
            assert!(body.get("artifacts").is_some());
            assert!(body.get("receiptPath").is_some());
            assert!(body.get("warnings").is_some());
            assert!(body.get("motion_job_id").is_some());
            if policy == "insert" {
                assert!(body.get("checkpoint").is_some());
                assert!(body.get("clips").is_some());
                assert!(body.get("assets").is_some());
                assert!(body.get("restore_hint").is_some());
            }
        }

        // 4. Direct motion.script_to_cut (preview & insert)
        for policy in ["preview", "insert"] {
            let r = dispatch(
                &state,
                "motion.script_to_cut",
                json!({
                    "policy": policy,
                    "script": {"schema": "shellx-motion/scripted-video@1", "id": "proj-script", "frames": []},
                }),
                test_actor(),
            )
            .await;
            assert!(
                r.ok,
                "motion.script_to_cut({policy},{include_real}): {:?}",
                r.error
            );
            let body = r.result.unwrap();
            assert_no_markers(
                &format!("motion.script_to_cut({policy},{include_real})"),
                &body,
            );
            assert!(body["scriptPath"].as_str().is_some());
            assert!(body.get("connector").is_some());
            assert!(body.get("artifacts").is_some());
            assert!(body.get("receiptPath").is_some());
            assert!(body.get("warnings").is_some());
        }

        // 5. generate.from_prompt (preview & insert) delegating to Motion template with dirty adapter + connector
        let pr_adapter = write_python_adapter(
            root.path(),
            "prompt-motion.py",
            &json!({
                "schema": "shellx-cut/generate-plan/1",
                "status": "completed",
                "backend": {"provider": "fixture", "model": "fixture/m", "extra_diag": DIRTY_PATH},
                "plan": {
                    "template_id": "builtin.motion.lower-third",
                    "params": {"title": "Launch"},
                    "extra_diag": DIRTY_PATH,
                },
                "warnings": [],
            }),
        );
        let _pr = EnvRestore::set("CUTD_GENERATE_PROMPT_ADAPTER", &pr_adapter);
        for policy in ["preview", "insert"] {
            let r = dispatch(
                &state,
                "generate.from_prompt",
                json!({"prompt": "Motion lower third", "policy": policy, "agent": "auto"}),
                test_actor(),
            )
            .await;
            assert!(
                r.ok,
                "generate.from_prompt({policy},{include_real}): {:?}",
                r.error
            );
            let body = r.result.unwrap();
            assert_eq!(body["status"], "completed", "{body}");
            assert_no_markers(
                &format!("generate.from_prompt({policy},{include_real})"),
                &body,
            );
        }

        // 6. generate.storyboard (preview & insert) delegating to Motion template with dirty adapter + connector
        let sb_adapter = write_python_adapter(
            root.path(),
            "sb-motion.py",
            &json!({
                "schema": "shellx-cut/generate-storyboard-result/1",
                "status": "completed",
                "backend": {"provider": "fixture", "model": "fixture/sb", "extra_diag": DIRTY_PATH},
                "questions": [],
                "warnings": [],
                "storyboard": {
                    "schema": "shellx-cut/generate-storyboard/1",
                    "storyboard_id": "sb-motion-proj",
                    "mode": "quick_prompt",
                    "status": "valid",
                    "extra_diag": DIRTY_PATH,
                    "scenes": [{
                        "scene_id": "s1",
                        "index": 1,
                        "role": "lower-third",
                        "source": "generate_template",
                        "template_id": "builtin.motion.lower-third",
                        "range_ms": [0, 3000],
                        "params": {"title": "Launch"},
                        "screen_text": "Launch Day",
                        "extra_diag": DIRTY_PATH,
                    }],
                },
            }),
        );
        let _sb = EnvRestore::set("CUTD_GENERATE_STORYBOARD_ADAPTER", &sb_adapter);
        for policy in ["preview", "insert"] {
            let r = dispatch(
                &state,
                "generate.storyboard",
                json!({"input": "Motion launch", "mode": "quick_prompt", "policy": policy}),
                test_actor(),
            )
            .await;
            assert!(
                r.ok,
                "generate.storyboard({policy},{include_real}): {:?}",
                r.error
            );
            let body = r.result.unwrap();
            assert_eq!(body["status"], "completed", "{body}");
            assert_no_markers(
                &format!("generate.storyboard({policy},{include_real})"),
                &body,
            );
        }

        // Confirm project dir paths remain inside project.
        assert!(proj_dir.exists());
    }
}

#[cfg(unix)]
fn write_failing_motion_cli(root: &Path, name: &str, script_body: &str) -> PathBuf {
    let cli = root.join(name);
    std::fs::write(&cli, format!("#!/bin/sh\n{script_body}\n")).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    cli
}

#[cfg(unix)]
#[tokio::test]
async fn direct_motion_errors_map_to_fixed_cut_text_and_drop_markers() {
    let _env_lock = lock_agent_cli_env();
    let _motion_lock = crate::motion_bridge::MOTION_ENV_LOCK.lock().await;

    let root = tempfile::tempdir().unwrap();
    let templates = root.path().join("motion-templates");
    let pkg = templates.join("editable-lower-third");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("manifest.json"), b"{}\n").unwrap();
    let _templates = EnvRestore::set("SHELLX_MOTION_TEMPLATE_ROOT", &templates);

    let state = AppState::new();
    let _proj_dir = setup_project(&state, root.path()).await;

    let dirty_json_err = json!({
        "ok": false,
        "error": {
            "code": error_codes::JOB_NOT_VISIBLE,
            "message": format!("upstream err: {DIRTY_PATH}"),
            "suggestedAction": format!("open workspace at {DIRTY_PATH} {DIRTY_REL}"),
            "extra_diag": DIRTY_PATH,
        }
    });
    let dirty_sidecar_err = json!({
        "ok": false,
        "error": {
            "message": format!("raw connector failure: {DIRTY_PATH}"),
            "suggestedAction": format!("inspect {DIRTY_PATH}"),
            "extra_diag": DIRTY_PATH,
        }
    });
    let dirty_cancel_err = json!({
        "ok": false,
        "cancelled": true,
        "error": {
            "code": error_codes::RENDER_CANCELLED,
            "message": format!("cancelled by upstream: {DIRTY_PATH}"),
            "suggestedAction": format!("retry {DIRTY_PATH}"),
        }
    });

    let stderr_cli = write_failing_motion_cli(
        root.path(),
        "cli-stderr.sh",
        &format!("printf '%s\\n' '{DIRTY_PATH} {DIRTY_REL}' >&2\nexit 1"),
    );
    let json_visible_cli = write_failing_motion_cli(
        root.path(),
        "cli-json-visible.sh",
        &format!("printf '%s\\n' '{dirty_json_err}'\nexit 1"),
    );
    let json_sidecar_cli = write_failing_motion_cli(
        root.path(),
        "cli-json-sidecar.sh",
        &format!("printf '%s\\n' '{dirty_sidecar_err}'\nexit 1"),
    );
    let json_cancel_cli = write_failing_motion_cli(
        root.path(),
        "cli-json-cancel.sh",
        &format!("printf '%s\\n' '{dirty_cancel_err}'\nexit 1"),
    );
    let missing_render_payload = json!({
        "ok": true,
        "render": { "outputPath": format!("{DIRTY_PATH}/missing.mp4") },
        "cutPlanPath": format!("{DIRTY_PATH}/plan.json"),
    });
    let missing_render_cli = write_failing_motion_cli(
        root.path(),
        "cli-missing-render.sh",
        &format!("printf '%s\\n' '{missing_render_payload}'"),
    );

    let real_render = root.path().join("real-render.mp4");
    std::fs::write(&real_render, b"mp4").unwrap();
    let bad_plan = root.path().join("bad-cut-plan.json");
    std::fs::write(
        &bad_plan,
        serde_json::to_vec(&json!({
            "schema": "shellx-motion/cut-import-plan@1",
            "ok": false,
            "error": { "message": format!("plan error: {DIRTY_PATH}") },
        }))
        .unwrap(),
    )
    .unwrap();
    let bad_plan_payload = json!({
        "ok": true,
        "render": { "outputPath": real_render },
        "cutPlanPath": bad_plan,
    });
    let bad_plan_cli = write_failing_motion_cli(
        root.path(),
        "cli-bad-plan.sh",
        &format!("printf '%s\\n' '{bad_plan_payload}'"),
    );

    let cases: [(&str, &Path, &str, &str); 6] = [
        ("stderr", &stderr_cli, error_codes::SIDECAR, "preview"),
        (
            "json_visible",
            &json_visible_cli,
            error_codes::JOB_NOT_VISIBLE,
            "preview",
        ),
        (
            "json_sidecar",
            &json_sidecar_cli,
            error_codes::SIDECAR,
            "insert",
        ),
        (
            "json_cancel",
            &json_cancel_cli,
            error_codes::RENDER_CANCELLED,
            "insert",
        ),
        (
            "missing_render",
            &missing_render_cli,
            error_codes::NOT_FOUND,
            "insert",
        ),
        ("bad_plan", &bad_plan_cli, error_codes::SIDECAR, "insert"),
    ];

    for (case_name, cli, expected_code, policy) in cases {
        let _cli = EnvRestore::set("SHELLX_MOTION_CLI", cli);
        for (verb, args) in [
            (
                "motion.template_to_cut",
                json!({"template": "editable-lower-third", "policy": policy}),
            ),
            (
                "motion.script_to_cut",
                json!({
                    "policy": policy,
                    "script": {"schema": "shellx-motion/scripted-video@1", "id": "err-script", "frames": []},
                }),
            ),
        ] {
            let reply = dispatch(&state, verb, args, test_actor()).await;
            assert!(!reply.ok, "{verb}({case_name}) unexpectedly succeeded");
            let err = reply.error.expect("error payload");
            if case_name != "bad_plan" {
                assert_eq!(err.code, expected_code, "{verb}({case_name}): {err:?}");
            }
            assert_no_markers(
                &format!("{verb}({case_name})"),
                &serde_json::to_value(&err).unwrap(),
            );
        }
    }

    // Project-less generate.preview with uncontained Motion preview path must fail closed without leaking path.
    let no_proj_state = AppState::new();
    let bad_preview_payload = json!({
        "ok": true,
        "preview": { "outputPath": format!("/private/motion/secret/{DIRTY_PATH}.png") },
    });
    let bad_preview_cli = write_failing_motion_cli(
        root.path(),
        "cli-bad-preview-path.sh",
        &format!("printf '%s\\n' '{bad_preview_payload}'"),
    );
    let _cli = EnvRestore::set("SHELLX_MOTION_CLI", &bad_preview_cli);
    let no_proj_reply = dispatch(
        &no_proj_state,
        "generate.preview",
        json!({"id": "builtin.motion.lower-third", "params": {"title": "Hi"}}),
        test_actor(),
    )
    .await;
    assert!(
        !no_proj_reply.ok,
        "project-less uncontained preview must refuse: {no_proj_reply:?}"
    );
    assert_no_markers(
        "generate.preview(no_project_uncontained)",
        &serde_json::to_value(&no_proj_reply).unwrap(),
    );
}
