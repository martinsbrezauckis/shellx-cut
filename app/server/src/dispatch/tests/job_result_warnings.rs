use super::{lock_agent_cli_env, test_actor, wait_job};
use crate::dispatch::dispatch;
use crate::jobs::JobState;
use crate::state::AppState;
use serde_json::{json, Value};

#[cfg(unix)]
#[tokio::test]
async fn enrich_job_warnings_do_not_expose_sidecar_outside_text() {
    use super::captions_refusal::SidecarEnv;
    use super::render_check_outcome::make_clip;
    use std::os::unix::fs::PermissionsExt;

    const STDERR_MARKER: &str = "FX205_ENRICH_STDERR_MARKER";
    const PATH_MARKER: &str = "fx205-enrich-secret-dir";

    let _env = lock_agent_cli_env();
    let root = tempfile::tempdir().unwrap();
    let sidecar_dir = root.path().join(PATH_MARKER);
    std::fs::create_dir_all(&sidecar_dir).unwrap();
    for script in ["instruments.py", "diarize_runner.py"] {
        std::fs::write(sidecar_dir.join(script), "").unwrap();
    }
    let python = sidecar_dir.join("python");
    std::fs::write(
        &python,
        format!("#!/bin/sh\nprintf '%s\\n' '{STDERR_MARKER}' \"$0 $*\" >&2\nexit 1\n"),
    )
    .unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).unwrap();

    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "enrich-warn", "dir": root.path().join("enrich-warn.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let clip = make_clip(root.path(), "enrich.mp4", 100);
    let _sidecar_env = SidecarEnv::with_python(&sidecar_dir, &python);
    let imported = dispatch(&state, "media.import", json!({"path": clip}), test_actor()).await;
    assert!(imported.ok, "{:?}", imported.error);
    let import_job = wait_job(
        &state,
        imported.result.unwrap()["job_id"].as_str().unwrap(),
        60,
    )
    .await;
    assert_eq!(import_job.state, JobState::Done, "{import_job:?}");
    let import_result = import_job.result.unwrap();
    if let Some(proxy_id) = import_result["proxy_job"].as_str() {
        wait_job(&state, proxy_id, 120).await;
    }
    let enrich_id = import_result["enrich_job"]
        .as_str()
        .expect("import must spawn enrich_job");
    let enrich_job = wait_job(&state, enrich_id, 120).await;
    assert_eq!(enrich_job.state, JobState::Done, "{enrich_job:?}");

    let status = dispatch(
        &state,
        "jobs.status",
        json!({"job_id": enrich_id}),
        test_actor(),
    )
    .await;
    assert!(status.ok, "{:?}", status.error);
    let seen = serde_json::to_string(&status.result.unwrap()).unwrap();
    for needle in [STDERR_MARKER, PATH_MARKER, "os error"] {
        assert!(
            !seen.contains(needle),
            "enrich job status leaked `{needle}`: {seen}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn render_verification_error_other_than_sound_maps_outside_text() {
    use super::captions_refusal::SidecarEnv;
    use super::render_check_outcome::project_with;
    use std::os::unix::fs::PermissionsExt;

    const STDERR_MARKER: &str = "FX205_VERIFY_STDERR_MARKER";
    const PATH_MARKER: &str = "fx205-verify-secret-dir";

    let _env = lock_agent_cli_env();
    let root = tempfile::tempdir().unwrap();
    let sidecar_dir = root.path().join(PATH_MARKER);
    std::fs::create_dir_all(&sidecar_dir).unwrap();
    for script in ["instruments.py", "diarize_runner.py"] {
        std::fs::write(sidecar_dir.join(script), "").unwrap();
    }
    let python = sidecar_dir.join("python");
    std::fs::write(
        &python,
        format!("#!/bin/sh\nprintf '%s\\n' '{STDERR_MARKER}' \"$0 $*\" >&2\nexit 1\n"),
    )
    .unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).unwrap();

    let (_proj_root, state) = project_with("verify-warn.mp4", 100).await;
    // Settle any pending enrich job before swapping the sidecar env.
    for job in state.jobs.list() {
        if matches!(job.state, JobState::Queued | JobState::Running) {
            wait_job(&state, &job.job_id, 120).await;
        }
    }

    let _sidecar_env = SidecarEnv::with_python(&sidecar_dir, &python);
    let rendered = dispatch(
        &state,
        "render.final",
        json!({"hardware": "off"}),
        test_actor(),
    )
    .await;
    assert!(rendered.ok, "{:?}", rendered.error);
    let render_job_id = rendered.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let render_job = wait_job(&state, &render_job_id, 180).await;
    assert_eq!(render_job.state, JobState::Done, "{render_job:?}");

    let status = dispatch(
        &state,
        "jobs.status",
        json!({"job_id": render_job_id}),
        test_actor(),
    )
    .await;
    assert!(status.ok, "{:?}", status.error);
    let res: Value = status.result.unwrap();
    for field in [
        &res["result"]["verification_error"],
        &res["result"]["verification_reason"],
        &res["result"]["checks_skipped"],
    ] {
        let seen = serde_json::to_string(field).unwrap();
        for needle in [STDERR_MARKER, PATH_MARKER, "os error"] {
            assert!(
                !seen.contains(needle),
                "render verification result field leaked `{needle}`: {seen}"
            );
        }
    }
    let receipt_path = res["result"]["receipt"].as_str().unwrap();
    let receipt: Value =
        serde_json::from_str(&std::fs::read_to_string(receipt_path).unwrap()).unwrap();
    let checks_text = serde_json::to_string(&receipt["checks"]).unwrap();
    for needle in [STDERR_MARKER, PATH_MARKER, "os error"] {
        assert!(
            !checks_text.contains(needle),
            "render receipt checks leaked `{needle}`: {checks_text}"
        );
    }
}

#[cfg(unix)]
#[test]
fn render_hw_fallback_retry_keeps_raw_ffmpeg_text_out_of_receipt_and_job_result() {
    use super::render_check_outcome::project_with;
    use std::os::unix::fs::PermissionsExt;

    const CHILD: &str = "CUT_HW_FALLBACK_RETRY_CHILD";
    const STDERR_MARKER: &str = "FX205_HW_FALLBACK_FFMPEG_STDERR";
    const PATH_MARKER: &str = "fx205-hw-fallback-secret-dir";

    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "dispatch::tests::job_result_warnings::render_hw_fallback_retry_keeps_raw_ffmpeg_text_out_of_receipt_and_job_result",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success(), "child hw fallback retry test failed");
        return;
    }

    let real_ffmpeg = cut_media::ffmpeg::ffmpeg_bin();
    let root = tempfile::tempdir().unwrap();
    let mock_ffmpeg = root.path().join("mock-ffmpeg.sh");
    std::fs::write(
        &mock_ffmpeg,
        format!(
            "#!/bin/sh\n\
             has_nvenc=0\n\
             has_lavfi=0\n\
             for arg in \"$@\"; do\n\
               case \"$arg\" in\n\
                 h264_nvenc) has_nvenc=1 ;;\n\
                 lavfi) has_lavfi=1 ;;\n\
               esac\n\
             done\n\
             if [ \"$has_nvenc\" -eq 1 ] && [ \"$has_lavfi\" -eq 1 ]; then\n\
               exit 0\n\
             fi\n\
             if [ \"$has_nvenc\" -eq 1 ]; then\n\
               printf '[h264_nvenc @ 0x7a01] InitializeEncoder failed: out of memory (10) %s /{PATH_MARKER}/clip.mp4\\nConversion failed!\\n' '{STDERR_MARKER}' >&2\n\
               exit 1\n\
             fi\n\
             exec \"$REAL_FFMPEG\" \"$@\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&mock_ffmpeg, std::fs::Permissions::from_mode(0o755)).unwrap();

    std::env::set_var("REAL_FFMPEG", &real_ffmpeg);
    std::env::set_var("SHELLX_CUT_FFMPEG", &mock_ffmpeg);
    std::env::remove_var("SHELLX_CUT_NO_HWENC");
    cut_media::toolpath::refresh_media_tools();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (_proj_root, state) = project_with("hw-retry.mp4", 100).await;
        for job in state.jobs.list() {
            if matches!(job.state, JobState::Queued | JobState::Running) {
                wait_job(&state, &job.job_id, 120).await;
            }
        }

        let rendered = dispatch(&state, "render.final", json!({}), test_actor()).await;
        assert!(rendered.ok, "{:?}", rendered.error);
        let render_job_id = rendered.result.unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_string();
        let render_job = wait_job(&state, &render_job_id, 180).await;
        assert_eq!(render_job.state, JobState::Done, "{render_job:?}");

        let status = dispatch(
            &state,
            "jobs.status",
            json!({"job_id": render_job_id}),
            test_actor(),
        )
        .await;
        assert!(status.ok, "{:?}", status.error);
        let res = status.result.unwrap();
        let encode = &res["result"]["encode"];
        assert_eq!(encode["encoder"], json!("libx264"), "{encode}");
        assert_eq!(encode["hardware_requested"], json!(true), "{encode}");
        assert_eq!(encode["hardware_used"], json!(false), "{encode}");
        let job_detail = encode["fallback_detail"]
            .as_str()
            .expect("job result encode.fallback_detail must be set");
        assert!(
            job_detail.contains("hw_device_out_of_memory"),
            "missing stable code in job result: {job_detail}"
        );

        let receipt_path = res["result"]["receipt"].as_str().unwrap();
        let receipt_text = std::fs::read_to_string(receipt_path).unwrap();
        let receipt: Value = serde_json::from_str(&receipt_text).unwrap();
        let receipt_detail = receipt["encode"]["fallback_detail"]
            .as_str()
            .expect("receipt encode.fallback_detail must be set");
        assert_eq!(receipt_detail, job_detail);

        let job_text = serde_json::to_string(&res).unwrap();
        for text in [&job_text, &receipt_text] {
            for needle in [
                STDERR_MARKER,
                PATH_MARKER,
                "InitializeEncoder",
                "0x7a01",
                "Conversion failed",
            ] {
                assert!(
                    !text.contains(needle),
                    "leaked `{needle}` into receipt or job result: {text}"
                );
            }
        }
    });
}

#[test]
fn marked_cut_error_converted_to_json_for_receipt_or_result_drops_arbitrary_outside_words() {
    use crate::dispatch::rendering::mark_output_checks_unmeasured;
    use crate::dispatch::verify_handlers::export_checks_collect;
    use std::collections::BTreeMap;

    const ARBITRARY_MSG: &str = "arbitrary vendor widget alpha";
    const ARBITRARY_CAUSE: &str = "arbitrary vendor detail beta";

    let marked = cut_core::CutError::new(
        cut_core::error_codes::FFMPEG,
        ARBITRARY_MSG,
        ARBITRARY_CAUSE,
    )
    .with_outside_text();

    let mut checks = vec![cut_core::CheckResult {
        name: cut_core::check_names::LUFS.into(),
        pass: true,
        details: json!({}),
        evidence: json!({}),
    }];
    mark_output_checks_unmeasured(&mut checks, &marked);
    let checks_json = serde_json::to_string(&checks).unwrap();
    assert!(
        !checks_json.contains(ARBITRARY_MSG) && !checks_json.contains(ARBITRARY_CAUSE),
        "mark_output_checks_unmeasured leaked arbitrary marked text: {checks_json}"
    );

    let dir = tempfile::tempdir().unwrap();
    let project = cut_core::Project::new("t", Default::default());
    let edl = cut_core::Edl::default();
    let mut source_errors = BTreeMap::new();
    source_errors.insert("a1".to_string(), marked);
    let export_checks = export_checks_collect::finished(
        &project,
        &edl,
        dir.path(),
        "op_000001",
        "r_1",
        &checks,
        &source_errors,
        &json!({}),
    );
    let export_checks_json = serde_json::to_string(&export_checks).unwrap();
    assert!(
        !export_checks_json.contains(ARBITRARY_MSG)
            && !export_checks_json.contains(ARBITRARY_CAUSE),
        "export_checks_collect::finished leaked arbitrary marked text: {export_checks_json}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn render_receipt_from_legacy_loudness_cache_carries_only_cut_wording() {
    use super::render_check_outcome::project_with;

    // No path or known pattern in it: only the error code can classify it.
    const RAW: &str = "Decoder initialization failed for fx205-legacy stream a.mov";

    let _env = lock_agent_cli_env();
    let (root, state) = project_with("legacy-cache.mp4", 100).await;
    for job in state.jobs.list() {
        if matches!(job.state, JobState::Queued | JobState::Running) {
            wait_job(&state, &job.job_id, 120).await;
        }
    }
    let project_dir = root.path().join("outcome.cutproj");
    let project: Value =
        serde_json::from_slice(&std::fs::read(project_dir.join("project.json")).unwrap()).unwrap();
    let (asset_id, asset) = project["assets"]
        .as_object()
        .unwrap()
        .iter()
        .next()
        .map(|(k, v)| (k.clone(), v.clone()))
        .unwrap();
    // An older build wrote the raw tool text into the cause.
    let legacy = json!({"assets": {asset_id.clone(): {
        "asset_id": asset_id, "asset_hash": asset["hash"],
        "target_lufs": -14.0, "integrated_lufs": null, "true_peak_dbtp": null,
        "within_tolerance": false, "true_peak_ok": false, "recommendation": "",
        "error": {"code": "ffmpeg", "message": "Decoder initialization failed for private stream",
            "cause": RAW, "suggested_action": "/home/x/secret"},
        "ts": "t", "at_op": "op_000001"
    }}});
    let receipts = project_dir.join("receipts");
    std::fs::create_dir_all(&receipts).unwrap();
    std::fs::write(
        receipts.join("check_source_loudness.json"),
        serde_json::to_string(&legacy).unwrap(),
    )
    .unwrap();

    let rendered = dispatch(
        &state,
        "render.final",
        json!({"hardware": "off"}),
        test_actor(),
    )
    .await;
    assert!(rendered.ok, "{:?}", rendered.error);
    let job_id = rendered.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let job = wait_job(&state, &job_id, 180).await;
    assert_eq!(job.state, JobState::Done, "{job:?}");
    let status = dispatch(
        &state,
        "jobs.status",
        json!({"job_id": job_id}),
        test_actor(),
    )
    .await;
    let res = status.result.unwrap();
    let receipt_path = res["result"]["receipt"].as_str().unwrap();
    let receipt_text = std::fs::read_to_string(receipt_path).unwrap();
    assert!(
        receipt_text.contains("The video tool could not finish this job"),
        "{receipt_text}"
    );
    let job_text = serde_json::to_string(&res).unwrap();
    for text in [&receipt_text, &job_text] {
        for needle in [
            "Decoder initialization",
            "fx205-legacy",
            "a.mov",
            "private stream",
            "/home/x/secret",
        ] {
            assert!(!text.contains(needle), "leaked `{needle}`: {text}");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn render_receipt_ignores_free_text_in_received_check_ledgers() {
    use super::render_check_outcome::project_with;
    use crate::dispatch::verify_handlers::export_checks_collect;

    const WORDS: &str = "/home/x/fx205-secret private advice";

    let _env = lock_agent_cli_env();
    let (root, state) = project_with("text-cache.mp4", 100).await;
    for job in state.jobs.list() {
        if matches!(job.state, JobState::Queued | JobState::Running) {
            wait_job(&state, &job.job_id, 120).await;
        }
    }
    let project_dir = root.path().join("outcome.cutproj");
    let project: Value =
        serde_json::from_slice(&std::fs::read(project_dir.join("project.json")).unwrap()).unwrap();
    let (asset_id, asset) = project["assets"]
        .as_object()
        .unwrap()
        .iter()
        .next()
        .map(|(k, v)| (k.clone(), v.clone()))
        .unwrap();
    let at_op = {
        let guard = state.project.read().await;
        export_checks_collect::current_at_op(guard.as_ref().unwrap())
    };
    let receipts = project_dir.join("receipts");
    std::fs::create_dir_all(&receipts).unwrap();
    let write = |name: &str, value: Value| {
        std::fs::write(receipts.join(name), serde_json::to_string(&value).unwrap()).unwrap()
    };
    write(
        "check_source_loudness.json",
        json!({"assets": {asset_id.clone(): {
            "asset_id": asset_id, "asset_hash": asset["hash"],
            "target_lufs": -14.0, "integrated_lufs": -20.0, "true_peak_dbtp": -3.0,
            "within_tolerance": false, "true_peak_ok": true, "recommendation": WORDS,
            "ts": "t", "at_op": at_op}}}),
    );
    write(
        "check_signal_scopes.json",
        json!({"ts": "t", "at_op": at_op, "scope": "timeline", "at_ms": 0, "pass": false,
            "flags": ["clipped_highlights", WORDS]}),
    );
    write(
        "check_delivery.json",
        json!({"ts": "t", "at_op": at_op, "word_count": 9, "pass": false,
            "flags": {"too_fast": true, "note": WORDS, "too_slow": WORDS}}),
    );

    let rendered = dispatch(
        &state,
        "render.final",
        json!({"hardware": "off"}),
        test_actor(),
    )
    .await;
    assert!(rendered.ok, "{:?}", rendered.error);
    let job_id = rendered.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let job = wait_job(&state, &job_id, 180).await;
    assert_eq!(job.state, JobState::Done, "{job:?}");
    let status = dispatch(
        &state,
        "jobs.status",
        json!({"job_id": job_id}),
        test_actor(),
    )
    .await;
    let res = status.result.unwrap();
    let receipt_text = std::fs::read_to_string(res["result"]["receipt"].as_str().unwrap()).unwrap();
    // Known flags and the numeric recommendation still make their normal findings.
    for known in [
        "Picture levels: clipped_highlights.",
        "The speaking pace or filler words need a look.",
        "6.0 LU quieter than the target",
    ] {
        assert!(
            receipt_text.contains(known),
            "missing `{known}`: {receipt_text}"
        );
    }
    let texts = [receipt_text, serde_json::to_string(&res).unwrap()];
    // The receipt and the job record must not carry the received words.
    for text in &texts {
        for needle in ["fx205-secret", "private advice", "/home/x"] {
            assert!(!text.contains(needle), "leaked `{needle}`: {text}");
        }
    }
}

/// Runs `render.final` over a project whose received `check_reframe_qc.json`
/// holds `reframe_id` (current operation, one scene to review, no error) and
/// returns the receipt text and the job status text.
#[cfg(unix)]
async fn render_with_received_reframe_ledger(reframe_id: &str) -> (String, String) {
    use super::render_check_outcome::project_with;
    use crate::dispatch::verify_handlers::export_checks_collect;

    let _env = lock_agent_cli_env();
    let (root, state) = project_with("reframe-cache.mp4", 100).await;
    for job in state.jobs.list() {
        if matches!(job.state, JobState::Queued | JobState::Running) {
            wait_job(&state, &job.job_id, 120).await;
        }
    }
    let project_dir = root.path().join("outcome.cutproj");
    let at_op = {
        let guard = state.project.read().await;
        export_checks_collect::current_at_op(guard.as_ref().unwrap())
    };
    let receipts = project_dir.join("receipts");
    std::fs::create_dir_all(&receipts).unwrap();
    std::fs::write(
        receipts.join("check_reframe_qc.json"),
        serde_json::to_string(&json!({"ts": "t", "at_op": at_op, "reframe_id": reframe_id,
            "review_count": 1, "scene_count": 3, "error": null}))
        .unwrap(),
    )
    .unwrap();
    let rendered = dispatch(
        &state,
        "render.final",
        json!({"hardware": "off"}),
        test_actor(),
    )
    .await;
    assert!(rendered.ok, "{:?}", rendered.error);
    let job_id = rendered.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let job = wait_job(&state, &job_id, 180).await;
    assert_eq!(job.state, JobState::Done, "{job:?}");
    let status = dispatch(
        &state,
        "jobs.status",
        json!({"job_id": job_id}),
        test_actor(),
    )
    .await;
    let res = status.result.unwrap();
    let receipt_text = std::fs::read_to_string(res["result"]["receipt"].as_str().unwrap()).unwrap();
    (receipt_text, serde_json::to_string(&res).unwrap())
}

#[cfg(unix)]
#[tokio::test]
async fn render_receipt_ignores_a_received_reframe_ledger_with_a_path_for_an_id() {
    let (receipt, status) = render_with_received_reframe_ledger("/home/x/private").await;
    assert!(
        !receipt.contains("Some scenes need a look at the subject framing."),
        "an invalid id drops the cached result: {receipt}"
    );
    // Look for the injected value itself: a bare "private" also matches the
    // macOS temporary folder (/private/var/...), which is in every output path.
    for text in [&receipt, &status] {
        for needle in ["/home/x", "x/private"] {
            assert!(!text.contains(needle), "leaked `{needle}`: {text}");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn render_receipt_keeps_the_framing_finding_for_a_valid_reframe_id() {
    let (receipt, _status) = render_with_received_reframe_ledger("reframe_007").await;
    assert!(
        receipt.contains("Some scenes need a look at the subject framing."),
        "{receipt}"
    );
    assert!(receipt.contains("reframe_007"), "{receipt}");
}
