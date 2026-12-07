//! Provenance of reply text: outside parser, I/O and journal text never reaches
//! a Generate refusal cause or an envelope warning (RULE-ERROR-TEXT-203).
use super::*;
use std::path::Path;

const OUTSIDE_TEXT: [&str; 9] = [
    "PARSER_MARKER",
    "os error",
    "No such file or directory",
    "Is a directory",
    "Access is denied",
    "line 1 column",
    "expected value",
    "invalid type",
    "unknown field",
];

fn assert_fixed_text(label: &str, value: &Value, extra: &[&str]) {
    let text = serde_json::to_string(value).unwrap();
    for marker in OUTSIDE_TEXT.iter().chain(extra.iter()) {
        assert!(
            !text.contains(marker),
            "{label} leaked outside text '{marker}': {text}"
        );
    }
}

fn write_context(root: &Path, name: &str, body: &str) -> std::ffi::OsString {
    let path = root.join(name);
    std::fs::write(&path, body).unwrap();
    path.into_os_string()
}

#[tokio::test]
async fn provider_context_parse_and_io_errors_map_to_fixed_cut_text_for_prompt_and_storyboard() {
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();
    let root = tempfile::tempdir_in(crate::provider_runtime::test_fixture_root()).unwrap();
    let v1 = "release-runner.provider-runtime/v1";
    let v2 = "release-runner.provider-runtime/v2";
    let contexts: Vec<(&str, std::ffi::OsString)> = vec![
        (
            "syntax",
            write_context(root.path(), "syntax.json", "{ PARSER_MARKER"),
        ),
        (
            "eof",
            write_context(root.path(), "eof.json", "{\"schema\":"),
        ),
        (
            "v1_shape",
            write_context(
                root.path(),
                "v1.json",
                &format!(
                    "{{\"schema\":\"{v1}\",\"admission\":\"PARSER_MARKER\",\"effectiveEnvironment\":{{}}}}"
                ),
            ),
        ),
        (
            "v1_unknown_field",
            write_context(
                root.path(),
                "v1-unknown.json",
                &format!("{{\"schema\":\"{v1}\",\"PARSER_MARKER\":1}}"),
            ),
        ),
        (
            "v2_shape",
            write_context(
                root.path(),
                "v2.json",
                &format!("{{\"schema\":\"{v2}\",\"providers\":\"PARSER_MARKER\"}}"),
            ),
        ),
        (
            "missing_file",
            root.path().join("PARSER_MARKER-missing.json").into_os_string(),
        ),
    ];
    for (name, context) in contexts {
        let _context = crate::provider_runtime::install_test_provider_context(context);
        for (verb, args) in [
            (
                "generate.from_prompt",
                json!({"prompt": "A short intro", "policy": "plan"}),
            ),
            (
                "generate.storyboard",
                json!({"input": "Launch video", "mode": "director_brief", "policy": "plan"}),
            ),
        ] {
            let state = AppState::new();
            let reply = dispatch(&state, verb, args, test_actor()).await;
            assert!(
                !reply.ok,
                "{verb}/{name}: a broken provider context must refuse"
            );
            let error = reply.error.expect("refusal error");
            assert_fixed_text(
                &format!("{verb}/{name}"),
                &serde_json::to_value(&error).unwrap(),
                &[],
            );
            assert!(!error.cause.is_empty(), "{verb}/{name}: cause is required");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn absent_selected_provider_keeps_its_distinct_cut_explanation() {
    use std::os::unix::fs::PermissionsExt;
    let _env_lock = lock_agent_cli_env();
    let _python = TestAdapterPythonEnv::install();
    let root = tempfile::tempdir_in(crate::provider_runtime::test_fixture_root()).unwrap();
    let executable = root.path().join("claude-bin");
    std::fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let home = root.path().join("synthetic-home");
    std::fs::create_dir(&home).unwrap();
    let context = write_context(
        root.path(),
        "context.json",
        &serde_json::to_string(&json!({
            "schema": "release-runner.provider-runtime/v1",
            "admission": {
                "schema": "release-runner.provider-runtime/v1",
                "resourceLease": "provider-login:test:claude",
                "enrollment": {
                    "id": "generate-claude", "provider": "claude", "userIdentity": "uid:1000",
                    "executable": {"path": executable, "sha256": "a".repeat(64)},
                    "runtimeCode": [], "canonicalEnvironment": {"home": home}
                }
            },
            "effectiveEnvironment": {"HOME": home, "PATH": "/usr/bin:/bin"}
        }))
        .unwrap(),
    );
    let _context = crate::provider_runtime::install_test_provider_context(context);
    for (verb, args, message) in [
        (
            "generate.from_prompt",
            json!({"prompt": "A short intro", "policy": "plan", "agent": "codex"}),
            "Generate planner provider is unavailable",
        ),
        (
            "generate.storyboard",
            json!({"input": "Launch video", "mode": "director_brief", "policy": "plan", "agent": "codex"}),
            "Generate storyboard provider is unavailable",
        ),
    ] {
        let state = AppState::new();
        let reply = dispatch(&state, verb, args, test_actor()).await;
        assert!(!reply.ok, "{verb}");
        let error = reply.error.unwrap();
        assert_eq!(error.message, message, "{verb}");
        assert_eq!(
            error.cause,
            "selected Generate planner provider 'codex' is absent from the admitted provider runtime context",
            "{verb}"
        );
    }
}

fn break_project_cache(project: &Path) {
    // A directory where project.json belongs makes the cache rename fail with
    // an operating-system error AFTER the journal append is durable.
    let cache = project.join("project.json");
    std::fs::remove_file(&cache).unwrap();
    std::fs::create_dir(&cache).unwrap();
}

fn warnings_of(reply: &VerbResult) -> Vec<Value> {
    reply
        .warnings
        .iter()
        .flatten()
        .map(|warning| serde_json::to_value(warning).unwrap())
        .collect()
}

fn assert_cache_warning(label: &str, warnings: &[Value], project_dir: &str) {
    let cache: Vec<&Value> = warnings
        .iter()
        .filter(|w| w["code"] == "project_cache_write_failed")
        .collect();
    assert!(
        !cache.is_empty(),
        "{label} lost its cache warning code: {warnings:?}"
    );
    assert_fixed_text(label, &json!(warnings), &[project_dir]);
    // The failure kind differs by operating system (a directory in the way is
    // "access denied" on Windows); the sentence is always one of Cut's four.
    let allowed = [
        "Cut could not finish a project file write: the file or folder was not found.",
        "Cut could not finish a project file write: access was denied.",
        "Cut could not finish a project file write: the disk is full.",
        "Cut could not finish a project file write: an unexpected file error occurred.",
    ];
    for warning in cache {
        assert!(
            allowed.iter().any(|text| warning["cause"] == *text),
            "{label}: {warning}"
        );
        assert!(warning["error_code"].is_string(), "{label}: {warning}");
    }
}

#[tokio::test]
async fn commit_warning_after_an_ordinary_edit_verb_carries_fixed_text_and_keeps_its_code() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project = root.path().join("warn-text.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "warn-text", "dir": project}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let track = dispatch(
        &state,
        "edit.add_track",
        json!({"kind": "video", "id": "title1"}),
        test_actor(),
    )
    .await;
    assert!(track.ok, "{:?}", track.error);
    break_project_cache(&project);
    let edit = dispatch(
        &state,
        "edit.track_lock",
        json!({"track": "title1", "on": true}),
        test_actor(),
    )
    .await;
    assert!(edit.ok, "{:?}", edit.error);
    assert_cache_warning(
        "edit.track_lock",
        &warnings_of(&edit),
        &root.path().to_string_lossy(),
    );
}

/// generate.insert lowers through a nested dispatch that drains and drops the
/// lowered verb's commit warnings (observed: the reply carries none). This
/// guard pins that no outside text appears anywhere in the reply when the
/// cache write fails after a Motion insert; the origin fix in
/// commit_state.rs covers the verbs whose own dispatch returns the warning.
#[cfg(unix)]
#[tokio::test]
async fn motion_generate_insert_with_a_failed_cache_write_carries_no_outside_text() {
    use super::motion_reply_projection::{setup_project, write_motion_marker_cli, EnvRestore};
    let _env_lock = lock_agent_cli_env();
    let _motion_lock = crate::motion_bridge::MOTION_ENV_LOCK.lock().await;
    let root = tempfile::tempdir().unwrap();
    let (cli, templates) = write_motion_marker_cli(root.path(), true);
    let _cli = EnvRestore::set("SHELLX_MOTION_CLI", &cli);
    let _templates = EnvRestore::set("SHELLX_MOTION_TEMPLATE_ROOT", &templates);
    let state = AppState::new();
    let project = setup_project(&state, root.path()).await;
    break_project_cache(&project);
    let insert = dispatch(
        &state,
        "generate.insert",
        json!({"id": "builtin.motion.lower-third", "params": {"title": "Hi"}}),
        test_actor(),
    )
    .await;
    assert!(insert.ok, "{:?}", insert.error);
    assert_fixed_text(
        "generate.insert(motion)",
        &serde_json::to_value(&insert.warnings).unwrap(),
        &[&root.path().to_string_lossy()],
    );
}

/// The receipt warning is appended by the outer dispatch of the controlled
/// verb itself, so it reaches the caller of an edit verb AND of generate.insert.
#[cfg(unix)]
#[tokio::test]
async fn receipt_warning_after_edit_and_generate_insert_carries_fixed_text_and_keeps_its_code() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project = root.path().join("receipt-text.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "receipt-text", "dir": project}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let track = dispatch(
        &state,
        "edit.add_track",
        json!({"kind": "video", "id": "title1"}),
        test_actor(),
    )
    .await;
    assert!(track.ok, "{:?}", track.error);
    // A receipt folder the process cannot write makes the receipt write fail
    // after the verb is already committed.
    let receipts = project.join("request-receipts");
    std::fs::create_dir(&receipts).unwrap();
    std::fs::set_permissions(&receipts, std::fs::Permissions::from_mode(0o555)).unwrap();
    let mut replies = Vec::new();
    for (verb, args) in [
        (
            "edit.track_lock",
            json!({"track": "title1", "on": true, "request_id": "request-receipt-text-1"}),
        ),
        (
            "generate.insert",
            json!({
                "id": "builtin.lower-third.clean", "params": {"name": "A"}, "track": "title1",
                "request_id": "request-receipt-text-2"
            }),
        ),
    ] {
        if verb == "generate.insert" {
            let unlocked = dispatch(
                &state,
                "edit.track_lock",
                json!({"track": "title1", "on": false}),
                test_actor(),
            )
            .await;
            assert!(unlocked.ok, "{:?}", unlocked.error);
        }
        replies.push((verb, dispatch(&state, verb, args, test_actor()).await));
    }
    std::fs::set_permissions(&receipts, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (verb, reply) in replies {
        assert!(reply.ok, "{verb}: {:?}", reply.error);
        let warnings = warnings_of(&reply);
        let receipt: Vec<&Value> = warnings
            .iter()
            .filter(|w| w["code"] == "request_receipt_write_failed")
            .collect();
        assert!(
            !receipt.is_empty(),
            "{verb}: receipt warning code lost: {warnings:?}"
        );
        assert_fixed_text(verb, &json!(warnings), &[&root.path().to_string_lossy()]);
        assert_eq!(
            receipt[0]["cause"], "Cut could not finish a project file write: access was denied.",
            "{verb}"
        );
    }
}

#[cfg(unix)]
mod restored_motion_sentence {
    use super::super::motion_reply_projection::EnvRestore;
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Cut wrote this refusal and its next step before the outside-text rule;
    /// only the path-bearing cause may change. The exact sentences are asserted.
    #[tokio::test]
    async fn missing_rendered_media_keeps_cuts_sentence_and_names_its_template_or_script_action() {
        let _env_lock = lock_agent_cli_env();
        let _motion_lock = crate::motion_bridge::MOTION_ENV_LOCK.lock().await;
        let root = tempfile::tempdir().unwrap();
        let templates = root.path().join("motion-templates");
        let pkg = templates.join("editable-lower-third");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("manifest.json"), b"{}\n").unwrap();
        let _templates = EnvRestore::set("SHELLX_MOTION_TEMPLATE_ROOT", &templates);
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name": "proj", "dir": root.path().join("proj.cutproj")}),
            test_actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let missing = root.path().join("PARSER_MARKER-missing.mp4");
        let payload = json!({
            "ok": true,
            "render": {"outputPath": missing},
            "cutPlanPath": root.path().join("plan.json"),
        });
        let cli = root.path().join("cli.sh");
        std::fs::write(&cli, format!("#!/bin/sh\nprintf '%s\\n' '{payload}'\n")).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _cli = EnvRestore::set("SHELLX_MOTION_CLI", &cli);
        for (verb, args, action) in [
            (
                "motion.template_to_cut",
                json!({"template": "editable-lower-third", "policy": "insert"}),
                "Render the Motion template again and retry the insert.",
            ),
            (
                "motion.script_to_cut",
                json!({
                    "policy": "insert",
                    "script": {"schema": "shellx-motion/scripted-video@1", "id": "s1", "frames": []},
                }),
                "Render the Motion script again and retry the insert.",
            ),
        ] {
            let reply = dispatch(&state, verb, args, test_actor()).await;
            assert!(!reply.ok, "{verb}");
            let error = reply.error.unwrap();
            assert_eq!(error.code, error_codes::NOT_FOUND, "{verb}: {error:?}");
            assert_eq!(
                error.message, "ShellX Motion rendered media was not found",
                "{verb}"
            );
            assert_eq!(error.suggested_action.as_deref(), Some(action), "{verb}");
            assert_fixed_text(verb, &serde_json::to_value(&error).unwrap(), &[]);
        }
    }
}

/// Provenance, not syntax: an error that came from a file operation carries an
/// io diagnostic, so its text is replaced by Cut's sentence for the code even
/// when it matches none of the path or OS-error patterns.
#[test]
fn delegated_io_errors_are_replaced_by_origin_not_by_text_pattern() {
    let io = std::io::Error::other("benign looking words only");
    let error = cut_core::CutError::from(io);
    assert!(error.io_diagnostic.is_some());
    assert!(
        error.cause.contains("benign looking words only"),
        "fixture must carry outside text: {error:?}"
    );
    let mapped = crate::generate_handlers::sanitize_delegated_generate_error(error);
    assert_fixed_text(
        "delegated io error",
        &serde_json::to_value(&mapped).unwrap(),
        &["benign looking words only"],
    );
    assert_eq!(mapped.code, error_codes::IO);
}

#[cfg(unix)]
async fn open_received_project_with_unwritable_journal(
    root: &Path,
) -> (AppState, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let project = root.join("received.cutproj");
    let setup = AppState::new();
    let created = dispatch(
        &setup,
        "project.create",
        json!({"name": "received", "dir": project}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let track = dispatch(
        &setup,
        "edit.add_track",
        json!({"kind": "video", "id": "title1"}),
        test_actor(),
    )
    .await;
    assert!(track.ok, "{:?}", track.error);
    drop(setup);
    let ops = project.join("ops.jsonl");
    std::fs::set_permissions(&ops, std::fs::Permissions::from_mode(0o444)).unwrap();

    let state = AppState::new();
    let opened = dispatch(
        &state,
        "project.open",
        json!({"path": project}),
        test_actor(),
    )
    .await;
    assert!(opened.ok, "received project must open: {:?}", opened.error);
    (state, ops)
}

#[cfg(unix)]
#[tokio::test]
async fn unwritable_ops_jsonl_through_generate_insert_maps_checkpoint_error_to_fixed_cut_text() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let (state, ops) = open_received_project_with_unwritable_journal(root.path()).await;
    let reply = dispatch(
        &state,
        "generate.insert",
        json!({"id": "builtin.lower-third.clean", "params": {"name": "A"}, "track": "title1"}),
        test_actor(),
    )
    .await;
    std::fs::set_permissions(&ops, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!reply.ok, "unwritable ops.jsonl must fail checkpoint");
    let error = reply.error.expect("checkpoint error");
    assert_eq!(error.code, error_codes::IO, "{error:?}");
    assert_fixed_text(
        "generate.insert(unwritable-ops)",
        &serde_json::to_value(&error).unwrap(),
        &[&root.path().to_string_lossy(), "Permission denied"],
    );
}

#[cfg(unix)]
#[tokio::test]
async fn unwritable_ops_jsonl_through_direct_motion_inserts_with_checkpoint_maps_to_fixed_cut_text()
{
    use super::motion_reply_projection::EnvRestore;
    use std::os::unix::fs::PermissionsExt;
    let _env_lock = lock_agent_cli_env();
    let _motion_lock = crate::motion_bridge::MOTION_ENV_LOCK.lock().await;
    let root = tempfile::tempdir().unwrap();
    let templates = root.path().join("motion-templates");
    let pkg = templates.join("editable-lower-third");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("manifest.json"), b"{}\n").unwrap();
    let _templates = EnvRestore::set("SHELLX_MOTION_TEMPLATE_ROOT", &templates);
    let render = root.path().join("render.mp4");
    std::fs::write(&render, b"rendered").unwrap();
    let payload = json!({
        "ok": true,
        "render": {"outputPath": render},
        "cutPlanPath": root.path().join("plan.json"),
    });
    let cli = root.path().join("cli.sh");
    std::fs::write(&cli, format!("#!/bin/sh\nprintf '%s\\n' '{payload}'\n")).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _cli = EnvRestore::set("SHELLX_MOTION_CLI", &cli);

    let (state, ops) = open_received_project_with_unwritable_journal(root.path()).await;
    for (verb, args) in [
        (
            "motion.template_to_cut",
            json!({"template": "editable-lower-third", "policy": "insert", "checkpoint": true}),
        ),
        (
            "motion.script_to_cut",
            json!({
                "policy": "insert",
                "checkpoint": true,
                "script": {"schema": "shellx-motion/scripted-video@1", "id": "s1", "frames": []},
            }),
        ),
    ] {
        let reply = dispatch(&state, verb, args, test_actor()).await;
        if reply.ok {
            std::fs::set_permissions(&ops, std::fs::Permissions::from_mode(0o644)).unwrap();
            panic!("{verb}: expected checkpoint failure");
        }
        let error = reply.error.expect("checkpoint error");
        assert_eq!(error.code, error_codes::IO, "{verb}: {error:?}");
        assert_fixed_text(
            verb,
            &serde_json::to_value(&error).unwrap(),
            &[&root.path().to_string_lossy(), "Permission denied"],
        );
    }
    std::fs::set_permissions(&ops, std::fs::Permissions::from_mode(0o644)).unwrap();
}

#[cfg(unix)]
#[test]
fn title_ffmpeg_failure_with_stderr_marker_through_generate_insert_drops_stderr_and_keeps_code() {
    use std::os::unix::fs::PermissionsExt;
    const CHILD: &str = "CUT_GEN_INSERT_FFMPEG_MARKER_CHILD";
    const MARKER: &str = "FFMPEG_STDERR_MARKER_WORDS_ONLY";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "dispatch::tests::generate_text_provenance::title_ffmpeg_failure_with_stderr_marker_through_generate_insert_drops_stderr_and_keeps_code",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success(), "child ffmpeg marker test failed");
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let ffmpeg = root.path().join("mock-ffmpeg.sh");
    std::fs::write(
        &ffmpeg,
        format!("#!/bin/sh\nprintf '%s' '{MARKER}' >&2\nexit 1\n"),
    )
    .unwrap();
    std::fs::set_permissions(&ffmpeg, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("SHELLX_CUT_FFMPEG", &ffmpeg);
    cut_media::toolpath::refresh_media_tools();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let state = AppState::new();
        let project = root.path().join("ffmpeg-fail.cutproj");
        let created = dispatch(
            &state,
            "project.create",
            json!({"name": "ffmpeg-fail", "dir": project}),
            test_actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let track = dispatch(
            &state,
            "edit.add_track",
            json!({"kind": "video", "id": "title1"}),
            test_actor(),
        )
        .await;
        assert!(track.ok, "{:?}", track.error);
        let reply = dispatch(
            &state,
            "generate.insert",
            json!({"id": "builtin.lower-third.clean", "params": {"name": "A"}, "track": "title1"}),
            test_actor(),
        )
        .await;
        assert!(!reply.ok, "failing mock ffmpeg must fail generate.insert");
        let error = reply.error.expect("ffmpeg error");
        assert_eq!(error.code, error_codes::FFMPEG, "{error:?}");
        assert_fixed_text(
            "generate.insert(ffmpeg)",
            &serde_json::to_value(&error).unwrap(),
            &[MARKER, &root.path().to_string_lossy()],
        );
    });
}

#[cfg(unix)]
#[tokio::test]
async fn motion_import_file_changed_during_read_keeps_cut_conflict_message_and_action_without_path()
{
    use super::motion_reply_projection::EnvRestore;
    use std::os::unix::fs::PermissionsExt;
    let _env_lock = lock_agent_cli_env();
    let _motion_lock = crate::motion_bridge::MOTION_ENV_LOCK.lock().await;
    let root = tempfile::tempdir().unwrap();
    let templates = root.path().join("motion-templates");
    let pkg = templates.join("editable-lower-third");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("manifest.json"), b"{}\n").unwrap();
    let _templates = EnvRestore::set("SHELLX_MOTION_TEMPLATE_ROOT", &templates);
    let render = root.path().join("render.mp4");
    std::fs::write(&render, b"rendered").unwrap();
    let plan = root.path().join("plan.json");
    std::fs::write(&plan, b"{}").unwrap();
    let payload = json!({
        "ok": true,
        "render": {"outputPath": render},
        "cutPlanPath": plan,
    });
    let cli = root.path().join("cli.sh");
    std::fs::write(&cli, format!("#!/bin/sh\nprintf '%s\\n' '{payload}'\n")).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _cli = EnvRestore::set("SHELLX_MOTION_CLI", &cli);

    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "proj", "dir": root.path().join("proj.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    for (verb, args) in [
        (
            "motion.template_to_cut",
            json!({"template": "editable-lower-third", "policy": "insert", "checkpoint": false}),
        ),
        (
            "motion.script_to_cut",
            json!({
                "policy": "insert",
                "checkpoint": false,
                "script": {"schema": "shellx-motion/scripted-video@1", "id": "s1", "frames": []},
            }),
        ),
    ] {
        crate::motion_bridge::arm_next_plan_read_mutation();
        let reply = dispatch(&state, verb, args, test_actor()).await;
        assert!(!reply.ok, "{verb}: changed plan must refuse");
        let error = reply.error.expect("conflict error");
        assert_eq!(error.code, error_codes::CONFLICT, "{verb}: {error:?}");
        assert_eq!(
            error.message, "Motion import file changed while it was read",
            "{verb}: {error:?}"
        );
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Wait for Motion to finish saving, then import again."),
            "{verb}: {error:?}"
        );
        assert_fixed_text(
            verb,
            &serde_json::to_value(&error).unwrap(),
            &[&root.path().to_string_lossy(), "plan.json"],
        );
    }
}

#[tokio::test]
async fn motion_import_file_changed_through_sanitizer_keeps_message_and_action_without_path() {
    let root = tempfile::tempdir().unwrap();
    let plan = root.path().join("plan.json");
    std::fs::write(&plan, b"{}").unwrap();
    crate::motion_bridge::arm_next_plan_read_mutation();
    let error = crate::motion_bridge::read_plan_for_conflict_test(plan).await;
    assert_eq!(error.code, error_codes::CONFLICT, "{error:?}");
    assert_eq!(
        error.message, "Motion import file changed while it was read",
        "{error:?}"
    );
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Wait for Motion to finish saving, then import again."),
        "{error:?}"
    );
    assert_fixed_text(
        "read_plan_for_conflict_test",
        &serde_json::to_value(&error).unwrap(),
        &[&root.path().to_string_lossy(), "plan.json"],
    );
}

#[test]
fn delegated_outside_detail_errors_are_replaced_by_origin_keeping_code() {
    let marker = "benign stderr tail words only";
    let error = cut_core::CutError::new(
        error_codes::FFMPEG,
        "ffmpeg exited with exit status: 1",
        marker,
    )
    .with_outside_text();
    let mapped = crate::generate_handlers::sanitize_delegated_generate_error(error);
    assert_fixed_text(
        "delegated ffmpeg outside_detail",
        &serde_json::to_value(&mapped).unwrap(),
        &[marker],
    );
    assert_eq!(mapped.code, error_codes::FFMPEG);
}

#[test]
fn outside_cause_marker_is_sanitized_in_generate_replies_without_path_syntax() {
    let marker = "benign looking stderr words only";
    let error = cut_core::CutError::new(error_codes::FFMPEG, "ffmpeg exited with an error", marker)
        .with_outside_cause();
    let mapped = crate::generate_handlers::sanitize_delegated_generate_error(error);
    assert_fixed_text(
        "delegated ffmpeg outside_cause",
        &serde_json::to_value(&mapped).unwrap(),
        &[marker],
    );
    assert_eq!(mapped.code, error_codes::FFMPEG);
}

#[tokio::test]
async fn title_write_errors_from_title_shape_are_sanitized_for_failed_jobs() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("title-write.cutproj");
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "title-write", "dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    // Block titles/ directory creation with a regular file so title_shape's
    // render_title_asset hits its OS error path.
    std::fs::write(project_dir.join("titles"), b"not a directory").unwrap();
    let reply = dispatch(
        &state,
        "title.add",
        json!({"text": "Hello", "range_ms": [0, 1000]}),
        test_actor(),
    )
    .await;
    assert!(!reply.ok, "title.add must fail when titles/ is a file");
    let raw_err = reply.error.unwrap();
    assert_eq!(
        raw_err.message, "could not prepare title files",
        "{raw_err:?}"
    );
    let job = state.jobs.create("title_remake");
    state.jobs.fail(&job.job_id, raw_err);
    let recorded = state.jobs.get(&job.job_id).unwrap().error.unwrap();
    let seen = serde_json::to_string(&recorded).unwrap();
    assert!(
        !seen.contains("os error") && !seen.contains("title-write.cutproj"),
        "failed job leaked title write OS/path detail: {seen}"
    );
}

/// A timeout or stall whose cleanup failed, and a missing tool whose spawn
/// failed, carry only Cut's own words (the operating-system error is logged at
/// the producer): a Generate/Motion reply shows them as written.
#[test]
fn timeout_stall_and_missing_tool_producers_reach_generate_replies_as_cuts_own_text() {
    const OS: &str = "forced reaper start failure os error 5";
    let timeout = cut_core::CutError::new(
        error_codes::FFMPEG,
        "operation timed out",
        "ffmpeg render: the operation-wide deadline elapsed",
    );
    cut_media::ffmpeg::attach_cleanup_failure(&timeout, &std::io::Error::other(OS));
    let missing = cut_media::tool_setup::missing_tool_error("ffprobe");
    for error in [timeout, missing] {
        let mapped = crate::generate_handlers::sanitize_delegated_generate_error(error.clone());
        assert_eq!(mapped.cause, error.cause, "{mapped:?}");
        assert_eq!(mapped.message, error.message, "{mapped:?}");
        assert_eq!(mapped.code, error.code);
        assert!(!mapped.cause.contains(OS), "{mapped:?}");
    }
}

#[tokio::test]
async fn malformed_args_parser_errors_map_to_fixed_cut_text_keeping_invalid_args() {
    let state = AppState::new();
    let marker_path = "/tmp/PARSER_MARKER/bad-arg";
    let win_marker_path = "C:\\PARSER_MARKER\\bad-arg";

    let results = vec![
        (
            "generate.preview",
            crate::generate_handlers::generate_preview(
                &state,
                json!({"id": "builtin.lower-third.clean", "width": marker_path}),
            )
            .await,
        ),
        (
            "generate.insert",
            crate::generate_handlers::generate_insert(
                &state,
                json!({"id": "builtin.lower-third.clean", "at_ms": win_marker_path}),
                test_actor(),
            )
            .await,
        ),
        (
            "generate.from_prompt",
            crate::generate_handlers::generate_from_prompt(
                &state,
                json!({"prompt": "Intro", "timeout_ms": marker_path}),
                test_actor(),
            )
            .await,
        ),
        (
            "generate.storyboard",
            crate::generate_handlers::generate_storyboard(
                &state,
                json!({"input": "Launch", "timeout_ms": win_marker_path}),
                test_actor(),
            )
            .await,
        ),
        (
            "motion.template_to_cut",
            crate::motion_bridge::motion_template_to_cut(
                &state,
                json!({"template": "editable-lower-third", "at_ms": marker_path}),
                test_actor(),
            )
            .await,
        ),
        (
            "motion.script_to_cut",
            crate::motion_bridge::motion_script_to_cut(
                &state,
                json!({"script": {"id": "s1"}, "checkpoint": win_marker_path}),
                test_actor(),
            )
            .await,
        ),
    ];

    for (verb, result) in results {
        let error = result.expect_err(&format!("{verb}: malformed args must refuse"));
        assert_eq!(error.code, error_codes::INVALID_ARGS, "{verb}: {error:?}");
        assert!(!error.cause.is_empty(), "{verb}: cause must be non-empty");
        assert_fixed_text(
            verb,
            &serde_json::to_value(&error).unwrap(),
            &[
                marker_path,
                win_marker_path,
                "expected u",
                "expected a boolean",
            ],
        );
    }

    for category in [
        serde_json::error::Category::Eof,
        serde_json::error::Category::Io,
        serde_json::error::Category::Syntax,
        serde_json::error::Category::Data,
    ] {
        let cause = crate::generate_handlers::json_args_parse_cause("verb arguments", category);
        assert!(cause.starts_with("verb arguments"));
        assert!(!cause.contains("line 1"));
    }
}

#[tokio::test]
async fn cut_refusals_name_field_and_allowed_values_without_caller_echo() {
    let state = AppState::new();
    let path_value = "/tmp/CALLER_PATH_SECRET/file";

    for verb in ["generate.preview", "generate.insert"] {
        let reply = dispatch(
            &state,
            verb,
            json!({
                "id": "builtin.lower-third.clean",
                "params": {
                    path_value: "value",
                    "name": "Ada"
                }
            }),
            test_actor(),
        )
        .await;
        assert!(!reply.ok, "{verb}: unknown params key must refuse");
        let error = reply.error.expect("unknown params key refusal");
        assert_eq!(error.code, error_codes::INVALID_ARGS, "{verb}: {error:?}");
        assert_fixed_text(
            &format!("{verb}(unknown_param)"),
            &serde_json::to_value(&error).unwrap(),
            &[path_value, "CALLER_PATH_SECRET"],
        );
        let combined = format!(
            "{} | {} | {}",
            error.message,
            error.cause,
            error.suggested_action.as_deref().unwrap_or("")
        );
        assert!(
            combined.contains("params"),
            "{verb}: must name params field: {error:?}"
        );
        assert!(
            combined.contains("name"),
            "{verb}: must name allowed param name: {error:?}"
        );
    }

    let checks = vec![
        (
            "generate.from_prompt(policy)",
            crate::generate_handlers::generate_from_prompt(
                &state,
                json!({"prompt": "Intro", "policy": path_value}),
                test_actor(),
            )
            .await,
            "policy",
            &["plan", "preview", "insert"][..],
        ),
        (
            "generate.from_prompt(agent)",
            crate::generate_handlers::generate_from_prompt(
                &state,
                json!({"prompt": "Intro", "agent": path_value}),
                test_actor(),
            )
            .await,
            "agent",
            &["auto", "claude", "codex", "grok"][..],
        ),
        (
            "generate.storyboard(mode)",
            crate::generate_handlers::generate_storyboard(
                &state,
                json!({"input": "Intro", "mode": path_value}),
                test_actor(),
            )
            .await,
            "mode",
            &[
                "auto",
                "quick_prompt",
                "director_brief",
                "script",
                "existing_media",
            ][..],
        ),
        (
            "generate.storyboard(policy)",
            crate::generate_handlers::generate_storyboard(
                &state,
                json!({"input": "Intro", "policy": path_value}),
                test_actor(),
            )
            .await,
            "policy",
            &["plan", "preview", "insert"][..],
        ),
        (
            "generate.storyboard(agent)",
            crate::generate_handlers::generate_storyboard(
                &state,
                json!({"input": "Intro", "agent": path_value}),
                test_actor(),
            )
            .await,
            "agent",
            &["auto", "claude", "codex", "grok"][..],
        ),
        (
            "motion.template_to_cut(policy)",
            crate::motion_bridge::motion_template_to_cut(
                &state,
                json!({"template": "editable-lower-third", "policy": path_value}),
                test_actor(),
            )
            .await,
            "policy",
            &["preview", "insert"][..],
        ),
        (
            "motion.script_to_cut(policy)",
            crate::motion_bridge::motion_script_to_cut(
                &state,
                json!({"script": {"id": "s1"}, "policy": path_value}),
                test_actor(),
            )
            .await,
            "policy",
            &["preview", "insert"][..],
        ),
    ];

    for (label, result, field, allowed) in checks {
        let error = result.expect_err(&format!("{label}: invalid {field} must refuse"));
        assert_eq!(error.code, error_codes::INVALID_ARGS, "{label}: {error:?}");
        assert_fixed_text(
            label,
            &serde_json::to_value(&error).unwrap(),
            &[path_value, "CALLER_PATH_SECRET"],
        );
        let combined = format!(
            "{} | {} | {}",
            error.message,
            error.cause,
            error.suggested_action.as_deref().unwrap_or("")
        );
        assert!(
            combined.contains(field),
            "{label}: must name {field}: {error:?}"
        );
        for choice in allowed {
            assert!(
                combined.contains(choice),
                "{label}: must list allowed {choice}: {error:?}"
            );
        }
    }
}

#[tokio::test]
async fn top_level_unknown_property_through_dispatch_hides_paths_and_names_plain_typos() {
    let state = AppState::new();
    let unix_path = "/tmp/CALLER_PATH_SECRET/file";
    let win_path = "C:\\CALLER\\x";

    let verbs_and_bases: Vec<(&str, Value, &[&str])> = vec![
        (
            "generate.preview",
            json!({"id": "builtin.lower-third.clean"}),
            &["id", "params", "width", "height", "frame_ms"],
        ),
        (
            "generate.insert",
            json!({"id": "builtin.lower-third.clean"}),
            &["id", "params", "at_ms", "track", "rationale"],
        ),
        (
            "generate.from_prompt",
            json!({"prompt": "Intro"}),
            &[
                "prompt",
                "policy",
                "agent",
                "template_id",
                "at_ms",
                "width",
                "height",
                "timeout_ms",
                "context",
                "rationale",
            ],
        ),
        (
            "generate.storyboard",
            json!({"input": "Intro"}),
            &[
                "input",
                "mode",
                "policy",
                "answers",
                "context",
                "agent",
                "timeout_ms",
                "rationale",
            ],
        ),
        (
            "motion.template_to_cut",
            json!({"template": "editable-lower-third"}),
            &[
                "template",
                "params",
                "policy",
                "out_dir",
                "at_ms",
                "track",
                "duration_ms",
                "dry_run_render",
                "checkpoint",
                "job_id",
                "rationale",
            ],
        ),
        (
            "motion.script_to_cut",
            json!({"script": {"id": "s1"}}),
            &[
                "script",
                "script_path",
                "policy",
                "out_dir",
                "at_ms",
                "track",
                "duration_ms",
                "dry_run_render",
                "checkpoint",
                "job_id",
                "rationale",
            ],
        ),
        (
            "edit.add_marker",
            json!({"at_ms": 0, "label": "beat"}),
            &["at_ms", "label", "note", "rationale"],
        ),
    ];

    for (verb, base, allowed_fields) in &verbs_and_bases {
        for bad_key in [unix_path, win_path] {
            let mut payload = base.as_object().unwrap().clone();
            payload.insert(bad_key.to_string(), json!(1));
            let reply = dispatch(&state, verb, Value::Object(payload), test_actor()).await;
            assert!(!reply.ok, "{verb} ({bad_key}) must refuse");
            let error = reply.error.expect("unknown top-level key refusal");
            assert_eq!(error.code, error_codes::INVALID_ARGS, "{verb}: {error:?}");
            let serialized = serde_json::to_string(&error).unwrap();
            for forbidden in [
                unix_path,
                "CALLER_PATH_SECRET",
                "/tmp/",
                win_path,
                "CALLER",
                "os error",
                "expected value",
                "invalid type",
                "line 1 column",
            ] {
                assert!(
                    !serialized.contains(forbidden),
                    "{verb} ({bad_key}) leaked '{forbidden}': {serialized}"
                );
            }
            assert!(
                error.message.contains("an unknown field"),
                "{verb} ({bad_key}) message must say 'an unknown field': {error:?}"
            );
            let action = error.suggested_action.as_deref().unwrap_or("");
            for field in *allowed_fields {
                assert!(
                    action.contains(field),
                    "{verb} ({bad_key}) action must list allowed field '{field}': {action}"
                );
            }
        }
    }

    for (verb, base, allowed_fields) in [
        (
            "generate.preview",
            json!({"id": "builtin.lower-third.clean"}),
            &["id", "params", "width", "height", "frame_ms"][..],
        ),
        (
            "edit.add_marker",
            json!({"at_ms": 0, "label": "beat"}),
            &["at_ms", "label", "note", "rationale"][..],
        ),
    ] {
        let mut payload = base.as_object().unwrap().clone();
        payload.insert("durationn".to_string(), json!(1000));
        let reply = dispatch(&state, verb, Value::Object(payload), test_actor()).await;
        assert!(!reply.ok, "{verb} (durationn) must refuse");
        let error = reply.error.expect("typo key refusal");
        assert_eq!(error.code, error_codes::INVALID_ARGS, "{verb}: {error:?}");
        assert!(
            error.message.contains("durationn"),
            "{verb}: plain typo should still be named in message: {error:?}"
        );
        let action = error.suggested_action.as_deref().unwrap_or("");
        assert!(
            action.contains("durationn"),
            "{verb}: plain typo should be named in action: {action}"
        );
        for field in allowed_fields {
            assert!(
                action.contains(field),
                "{verb} (durationn) action must list allowed field '{field}': {action}"
            );
        }
    }
}

#[tokio::test]
async fn generate_not_found_and_list_filter_hide_path_shaped_inputs() {
    for template in &crate::generate::registry().templates {
        assert!(
            crate::generate_handlers::is_catalog_id_shape(&template.id),
            "embedded catalog id '{}' must match is_catalog_id_shape",
            template.id
        );
    }

    let state = AppState::new();
    let unix_path = "/tmp/CALLER_PATH_SECRET/file";
    let win_path = "C:\\CALLER\\x";

    for verb in ["generate.describe", "generate.preview", "generate.insert"] {
        for bad_id in [unix_path, win_path] {
            let reply = dispatch(&state, verb, json!({"id": bad_id}), test_actor()).await;
            assert!(!reply.ok, "{verb} ({bad_id}) must refuse");
            let error = reply.error.expect("unknown template id refusal");
            assert_eq!(error.code, error_codes::NOT_FOUND, "{verb}: {error:?}");
            let serialized = serde_json::to_string(&error).unwrap();
            for forbidden in [unix_path, "CALLER_PATH_SECRET", "/tmp/", win_path, "CALLER"] {
                assert!(
                    !serialized.contains(forbidden),
                    "{verb} ({bad_id}) leaked '{forbidden}': {serialized}"
                );
            }
            assert!(
                error.message.contains("that Generate template id"),
                "{verb} ({bad_id}) must use generic id label: {error:?}"
            );
            assert!(
                error
                    .suggested_action
                    .as_deref()
                    .unwrap_or("")
                    .contains("generate.list"),
                "{verb} ({bad_id}) action must name generate.list: {error:?}"
            );
        }

        let catalog_shaped = "builtin.lower-third.missing";
        let reply = dispatch(&state, verb, json!({"id": catalog_shaped}), test_actor()).await;
        assert!(!reply.ok, "{verb} ({catalog_shaped}) must refuse");
        let error = reply.error.expect("missing catalog-shaped id refusal");
        assert_eq!(error.code, error_codes::NOT_FOUND, "{verb}: {error:?}");
        assert!(
            error.message.contains(catalog_shaped),
            "{verb}: catalog-shaped id should still be named: {error:?}"
        );
        assert!(
            error
                .suggested_action
                .as_deref()
                .unwrap_or("")
                .contains("generate.list"),
            "{verb}: action must name generate.list: {error:?}"
        );
    }

    for (field, bad_val, expected_choice) in [
        ("kind", unix_path, "title"),
        ("source", win_path, "builtin"),
    ] {
        let mut obj = serde_json::Map::new();
        obj.insert(field.to_string(), json!(bad_val));
        let error = crate::generate_handlers::generate_list(Value::Object(obj))
            .await
            .expect_err("direct invalid filter must refuse");
        assert_eq!(error.code, error_codes::INVALID_ARGS, "{field}: {error:?}");
        let serialized = serde_json::to_string(&error).unwrap();
        for forbidden in [unix_path, "CALLER_PATH_SECRET", "/tmp/", win_path, "CALLER"] {
            assert!(
                !serialized.contains(forbidden),
                "generate_list({field}) leaked '{forbidden}': {serialized}"
            );
        }
        assert!(
            error.message.contains(field),
            "generate_list({field}) must name {field}: {error:?}"
        );
        assert!(
            error
                .suggested_action
                .as_deref()
                .unwrap_or("")
                .contains(expected_choice),
            "generate_list({field}) action must list allowed choices: {error:?}"
        );
    }
}
