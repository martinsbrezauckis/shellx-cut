//! Exercise caption setup disk checks through the real dispatch path.

use super::*;

pub(super) async fn caption_download_refuses_low_stage_or_cache_before_creating_a_job() {
    use crate::doctor::setup_disk::{TestFreeProbe, TEST_FREE_PROBE};
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let root = env.sidecar_data_dir.join("models");
    let key = sha256_hex("nemo-parakeet-tdt-0.6b-v3");
    let stage = root.join(format!(".{key}.staging"));
    let cache = stage.join(".cache/huggingface/download");
    let dest = root.join(key);
    fs::create_dir_all(&cache).unwrap();
    fs::create_dir_all(&dest).unwrap();
    let state = AppState::new();

    for model_only in [false, true] {
        if model_only {
            let bin = env.sidecar_data_dir.join(".venv/bin");
            fs::create_dir_all(&bin).unwrap();
            fs::copy(tmp.path().join("managed-python"), bin.join("python")).unwrap();
            fs::set_permissions(bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        for low in [&stage, &cache, &dest] {
            let path = low.clone();
            let probe: TestFreeProbe = std::sync::Arc::new(move |p| {
                Some(if p == path {
                    300 * 1024 * 1024
                } else {
                    u64::MAX
                })
            });
            TEST_FREE_PROBE.with(|slot| *slot.borrow_mut() = Some(probe));
            let refused = crate::dispatch::dispatch(
                &state,
                "system.setup_perception",
                json!({"warm_model":true}),
                test_actor(),
            )
            .await;
            let error = refused.error.expect("must refuse before starting a job");
            assert_eq!(error.code, cut_core::error_codes::NOT_ENOUGH_SPACE);
            assert!(
                error.cause.contains(low.to_str().unwrap()),
                "{}",
                error.cause
            );
        }
    }
    let jobs = crate::dispatch::dispatch(&state, "jobs.list", json!({}), test_actor()).await;
    assert!(jobs.result.unwrap()["jobs"].as_array().unwrap().is_empty());
    assert!(!tmp.path().join("model_started").exists());
}

pub(super) async fn model_only_retry_checks_missing_manifest_bytes_not_full_install_floor() {
    let tmp = tempfile::tempdir().unwrap();
    let env = FakePerceptionEnv::setup(tmp.path());
    let bin = env.sidecar_data_dir.join(".venv/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(tmp.path().join("managed-python"), bin.join("python")).unwrap();
    fs::set_permissions(bin.join("python"), fs::Permissions::from_mode(0o755)).unwrap();
    env.write_parakeet_files("nemo-parakeet-tdt-0.6b-v3");
    let model = env
        .sidecar_data_dir
        .join("models")
        .join(sha256_hex("nemo-parakeet-tdt-0.6b-v3"));
    fs::remove_file(model.join("vocab.txt")).unwrap();
    fs::write(&env.forbid_uv_flag, b"1").unwrap();
    let low: crate::doctor::setup_disk::TestFreeProbe =
        std::sync::Arc::new(|_| Some(200 * 1024 * 1024));
    crate::doctor::setup_disk::TEST_FREE_PROBE.with(|slot| *slot.borrow_mut() = Some(low));
    let state = AppState::new();
    let refused = crate::dispatch::dispatch(
        &state,
        "system.setup_perception",
        json!({"warm_model":true}),
        test_actor(),
    )
    .await;
    assert_eq!(
        refused.error.unwrap().code,
        cut_core::error_codes::NOT_ENOUGH_SPACE
    );
    let probe: crate::doctor::setup_disk::TestFreeProbe =
        std::sync::Arc::new(|_| Some(300 * 1024 * 1024));
    crate::doctor::setup_disk::TEST_FREE_PROBE.with(|slot| *slot.borrow_mut() = Some(probe));
    let job = run_setup_job(&state).await;
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(job["result"]["model_warmed"], true, "{job}");
}
