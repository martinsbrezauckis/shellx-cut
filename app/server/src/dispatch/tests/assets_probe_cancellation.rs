//! Cancellation while the Antigravity capability probe owns its child process.
use super::*;

struct RestorePath(Option<std::ffi::OsString>);
impl Drop for RestorePath {
    fn drop(&mut self) {
        match &self.0 {
            Some(value) => std::env::set_var("PATH", value),
            None => std::env::remove_var("PATH"),
        }
    }
}

#[tokio::test]
async fn assets_generate_refuses_missing_provider_before_start() {
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    const CHILD: &str = "SHELLX_CUT_MISSING_PROVIDER_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "dispatch::tests::assets_probe_cancellation::assets_generate_refuses_missing_provider_before_start",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    assert!(
        dispatch(
            &state,
            "project.create",
            json!({"name":"missing-provider","dir":dir.path().join("missing-provider.cutproj")}),
            test_actor()
        )
        .await
        .ok
    );
    // The provider test needs the media presence gate to pass even though its
    // private PATH deliberately contains no provider programs. These files
    // are only checked for presence; this test does not launch media tools.
    for stem in ["ffmpeg", "ffprobe"] {
        std::fs::write(
            dir.path()
                .join(format!("{stem}{}", std::env::consts::EXE_SUFFIX)),
            b"fixture",
        )
        .unwrap();
    }
    let _path = RestorePath(std::env::var_os("PATH"));
    std::env::set_var("PATH", dir.path());
    for (provider, name) in [
        ("codex", "Codex"),
        ("grok", "Grok"),
        ("antigravity", "Antigravity"),
    ] {
        let result = dispatch(
            &state,
            "assets.generate",
            json!({"prompt":"a picture","provider":provider,"kind":"image"}),
            test_actor(),
        )
        .await;
        assert!(
            !result.ok,
            "missing provider must be refused before a job is queued"
        );
        let error = result.error.unwrap();
        assert!(error.message.contains(&format!("{name} is not installed")));
        assert!(error.suggested_action.is_some());
    }
    assert!(state.jobs.list().is_empty());
}

#[tokio::test]
async fn assets_generate_sibling_providers_report_readiness_and_failures() {
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    assert!(
        dispatch(
            &state,
            "project.create",
            json!({"name":"sibling-providers","dir":dir.path().join("sibling-providers.cutproj")}),
            test_actor()
        )
        .await
        .ok
    );
    for (provider, executable, name) in [
        ("grok", "grok", "Grok"),
        ("antigravity", "agy", "Antigravity"),
    ] {
        let witness = dir.path().join(format!("{provider}-started"));
        let cli = generation_cli::FakeGenerationCli::install_as(
            dir.path(),
            executable,
            generation_cli::FakeGenerationCliConfig::waiting().log_invocations(witness.clone()),
        );
        let command = crate::gen::provider_child_command(provider, executable).unwrap();
        let mut report = crate::doctor::scan_minimal();
        report.cards.push(crate::doctor::Card {
            id: format!("judge.{provider}"), kind: "judge".into(), status: crate::doctor::CardStatus::Degraded,
            source: None, version: None, hint: None,
            details: json!({"chat":{"resolved":command.executable(),"authenticated":"no","ready":false}}),
        });
        *state.doctor.write().await = Some(report);
        let refused = dispatch(
            &state,
            "assets.generate",
            json!({"prompt":"a picture","provider":provider,"kind":"image"}),
            test_actor(),
        )
        .await;
        assert!(!refused.ok, "{provider} must be refused");
        assert!(refused
            .error
            .unwrap()
            .message
            .contains(&format!("{name} is installed but not signed in")));
        assert!(!witness.exists());
        *state.doctor.write().await = None;
        drop(cli);
        for auth in [true, false] {
            let witness = dir.path().join(format!("{provider}-{auth}"));
            let config =
                generation_cli::FakeGenerationCliConfig::waiting().log_invocations(witness.clone());
            let _cli = generation_cli::FakeGenerationCli::install_as(
                dir.path(),
                executable,
                if auth { config.auth_failure() } else { config },
            );
            let queued = dispatch(
                &state,
                "assets.generate",
                json!({"prompt":format!("{provider}-{auth}"),"provider":provider,"kind":"image"}),
                test_actor(),
            )
            .await;
            assert!(queued.ok, "{:?}", queued.error);
            let record = wait_job(
                &state,
                queued.result.as_ref().unwrap()["job_id"].as_str().unwrap(),
                60,
            )
            .await;
            let error = record.error.unwrap();
            assert!(witness.exists(), "{provider} generation must start");
            assert!(
                error.message.contains(if auth {
                    "not signed in"
                } else {
                    "did not create"
                }),
                "{}",
                error.message
            );
            assert!(error.suggested_action.is_some());
            for forbidden in ["/cache", "\\cache", "https://", "CLI tail", "diagnostic:"] {
                assert!(!error.message.contains(forbidden), "{}", error.message);
            }
        }
    }
}

#[tokio::test]
async fn assets_generate_refuses_signed_out_provider_before_start() {
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"signed-out","dir":dir.path().join("signed-out.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok);
    let witness = dir.path().join("started");
    let auth_probe = dir.path().join("auth-status-reached");
    let _cli = generation_cli::FakeGenerationCli::install(
        dir.path(),
        generation_cli::FakeGenerationCliConfig::waiting()
            .signed_out()
            .log_auth_probes(auth_probe.clone())
            .log_invocations(witness.clone()),
    );
    // This case starts from a confirmed signed-out provider. A fresh status
    // process can miss its bounded probe under load; that means "unknown",
    // not "signed out". Keep the matching Doctor snapshot so this assertion
    // tests the refusal even when that optional live refresh is unavailable.
    let command = crate::gen::provider_child_command("codex", "codex").unwrap();
    let mut report = crate::doctor::scan_minimal();
    report.cards.push(crate::doctor::Card {
        id: "judge.codex".into(),
        kind: "judge".into(),
        status: crate::doctor::CardStatus::Degraded,
        source: None,
        version: None,
        hint: None,
        details: json!({"chat":{"resolved":command.executable(),"authenticated":"no","ready":false}}),
    });
    *state.doctor.write().await = Some(report);
    let result = dispatch(
        &state,
        "assets.generate",
        json!({"prompt":"a picture","provider":"codex","kind":"image"}),
        test_actor(),
    )
    .await;
    assert!(
        auth_probe.exists(),
        "signed-out status probe never reached the fixture: {result:?}"
    );
    assert!(
        !result.ok,
        "signed-out provider must be refused before a job is queued: {result:?}"
    );
    assert!(!witness.exists(), "generation command must not start");
    assert!(state.jobs.list().is_empty(), "no job must have been queued");
    let error = result.error.unwrap();
    assert!(error.message.contains("not signed in"), "{error:?}");
    assert!(error.suggested_action.is_some());
}

#[tokio::test]
async fn assets_generate_reports_expired_session_and_missing_output_without_raw_text() {
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    assert!(dispatch(&state, "project.create", json!({"name":"generation-failures","dir":dir.path().join("generation-failures.cutproj")}), test_actor()).await.ok);
    for auth in [false, true] {
        let witness = dir.path().join(if auth { "auth-run" } else { "empty-run" });
        let config =
            generation_cli::FakeGenerationCliConfig::waiting().log_invocations(witness.clone());
        let _cli = generation_cli::FakeGenerationCli::install(
            dir.path(),
            if auth { config.auth_failure() } else { config },
        );
        let queued = dispatch(&state, "assets.generate", json!({"prompt":if auth { "expired" } else { "empty" },"provider":"codex","kind":"image"}), test_actor()).await;
        assert!(queued.ok, "{:?}", queued.error);
        let record = wait_job(
            &state,
            queued.result.as_ref().unwrap()["job_id"].as_str().unwrap(),
            60,
        )
        .await;
        let error = record.error.unwrap();
        assert!(witness.exists(), "generation command must have run");
        if auth {
            assert!(error.message.contains("not signed in"), "{}", error.message);
            assert!(error
                .suggested_action
                .as_deref()
                .unwrap()
                .contains("codex login"));
        } else {
            assert!(
                error.message.contains("did not create"),
                "{}",
                error.message
            );
            assert!(error
                .suggested_action
                .as_deref()
                .unwrap()
                .contains("Try again"));
        }
        for forbidden in ["/cache", "\\cache", "https://", "CLI tail"] {
            assert!(!error.message.contains(forbidden), "{}", error.message);
        }
    }
}

#[tokio::test]
async fn assets_generate_cancel_during_capability_probe_preserves_user_outcome() {
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let project = dir.path().join("probe-cancel.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"probe-cancel","dir":project}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let witness = dir.path().join("help-started.txt");
    let invocations = dir.path().join("generation-started.txt");
    let _cli = generation_cli::FakeGenerationCli::install_as(
        dir.path(),
        "agy",
        generation_cli::FakeGenerationCliConfig::waiting()
            .with_delayed_probe(witness.clone())
            .log_invocations(invocations.clone()),
    );
    let queued = dispatch(
        &state,
        "assets.generate",
        json!({"prompt":"cancel before generation","provider":"antigravity","kind":"image","timeout_ms":30000}),
        test_actor(),
    )
    .await;
    assert!(queued.ok, "{:?}", queued.error);
    let id = queued.result.as_ref().unwrap()["job_id"].as_str().unwrap();
    // The fake `--help` child writes its witness file once it runs. Process
    // start-up can take seconds on a busy machine, so wait for the file itself
    // and use the limit only to catch a child that never starts.
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        while !witness.is_file() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("real --help child must start before cancellation");
    // The test-only worker drain is 500 ms. A real child can still be
    // shutting down at that point, so retry only the explicit pending state.
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let mut cancellation_pending = false;
        loop {
            let result = dispatch(&state, "jobs.cancel", json!({"job_id":id}), test_actor()).await;
            if result.ok {
                break;
            }
            let pending = state.jobs.get(id).unwrap();
            // A worker can finish between retries and remove its active task.
            // The active-only API then reports conflict; accept that only after
            // our pending request and the exact user-cancelled terminal state.
            if cancellation_pending
                && result.error.as_ref().map(|error| error.code.as_str()) == Some("conflict")
                && pending.outcome == Some(crate::jobs::JobOutcome::Cancelled)
                && pending.outcome_reason == Some(crate::jobs::JobOutcomeReason::UserCancelled)
            {
                break;
            }
            assert_eq!(
                result.error.as_ref().map(|error| error.code.as_str()),
                Some("job_cancel_pending"),
                "unexpected cancellation failure: {:?}",
                result.error
            );
            cancellation_pending = true;
            assert!(
                matches!(
                    pending.outcome,
                    None | Some(crate::jobs::JobOutcome::Cancelled)
                ),
                "probe cancellation must not become another terminal outcome: {:?}",
                pending.outcome
            );
            if pending.outcome == Some(crate::jobs::JobOutcome::Cancelled) {
                assert_eq!(
                    pending.outcome_reason,
                    Some(crate::jobs::JobOutcomeReason::UserCancelled)
                );
            }
            assert!(
                !invocations.exists(),
                "generation must not start while probe cancellation is pending"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("capability-probe child did not finish stopping within a minute");
    let record = state.jobs.get(id).unwrap();
    assert_eq!(record.state, crate::jobs::JobState::Failed);
    assert_eq!(record.outcome, Some(crate::jobs::JobOutcome::Cancelled));
    assert_eq!(
        record.outcome_reason,
        Some(crate::jobs::JobOutcomeReason::UserCancelled)
    );
    assert_eq!(record.error.as_ref().unwrap().code, "job_cancelled");
    assert!(
        !invocations.exists(),
        "generation must not start after probe cancellation"
    );
    let runs = project.join("cache/gen/runs");
    assert!(!runs.exists() || std::fs::read_dir(runs).unwrap().next().is_none());
}

#[tokio::test]
async fn assets_generate_uncancelled_provider_failure_remains_true_failure() {
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"probe-failure","dir":dir.path().join("probe-failure.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let _cli = generation_cli::FakeGenerationCli::install_as(
        dir.path(),
        "agy",
        generation_cli::FakeGenerationCliConfig::waiting(),
    );
    let queued = dispatch(
        &state,
        "assets.generate",
        json!({"prompt":"no output fixture","provider":"antigravity","kind":"image","timeout_ms":30000}),
        test_actor(),
    )
    .await;
    assert!(queued.ok, "{:?}", queued.error);
    let record = wait_job(
        &state,
        queued.result.as_ref().unwrap()["job_id"].as_str().unwrap(),
        60,
    )
    .await;
    assert_eq!(record.outcome, Some(crate::jobs::JobOutcome::Failed));
    assert_eq!(
        record.outcome_reason,
        Some(crate::jobs::JobOutcomeReason::TrueFailure)
    );
    assert_eq!(record.error.as_ref().unwrap().code, "generation_failed");
}

/// A probe that only runs out of time is not a verdict on the provider. The
/// person or agent must be told to try again, and the failure must not read
/// like "the CLI cannot do this".
#[tokio::test]
async fn assets_generate_probe_timeout_is_a_retry_message_not_an_unsupported_cli() {
    struct ResetProbeLimits;
    impl Drop for ResetProbeLimits {
        fn drop(&mut self) {
            *crate::chat::broker::TEST_PROBE_LIMITS_MS
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = (0, 0);
        }
    }
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"probe-timeout","dir":dir.path().join("probe-timeout.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    // The fake `--help` child sleeps 30 s; both attempts are cut after 300 ms.
    let _cli = generation_cli::FakeGenerationCli::install_as(
        dir.path(),
        "agy",
        generation_cli::FakeGenerationCliConfig::waiting()
            .with_delayed_probe(dir.path().join("help-started.txt")),
    );
    *crate::chat::broker::TEST_PROBE_LIMITS_MS
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = (300, 300);
    let _reset = ResetProbeLimits;
    let queued = dispatch(
        &state,
        "assets.generate",
        json!({"prompt":"probe timeout","provider":"antigravity","kind":"image","timeout_ms":30000}),
        test_actor(),
    )
    .await;
    assert!(queued.ok, "{:?}", queued.error);
    let record = wait_job(
        &state,
        queued.result.as_ref().unwrap()["job_id"].as_str().unwrap(),
        60,
    )
    .await;
    let error = record.error.expect("a timed-out probe fails the job");
    assert!(
        error
            .message
            .contains("did not answer its readiness check in time")
            && error.message.contains("Try again"),
        "message must say it timed out and what to do: {}",
        error.message
    );
    assert!(
        !error.message.contains("does not meet"),
        "a timeout must not be reported as an unsupported CLI: {}",
        error.message
    );
}
