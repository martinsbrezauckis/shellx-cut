use super::setup_disk::{require_destination_free_space, require_free_bytes};
use cut_core::error_codes;
use std::path::Path;

#[test]
fn free_bytes_threshold_refuses_below_minimum_and_allows_equal_or_unknown() {
    let dest = Path::new("/tmp/shellx-cut/matte/matanyone");
    let probe = Path::new("/tmp");
    let min = 4 * 1024 * 1024 * 1024;

    assert!(require_free_bytes("Cleaner background removal", dest, probe, None, min).is_ok());
    assert!(require_free_bytes("Cleaner background removal", dest, probe, Some(min), min).is_ok());

    let err = require_free_bytes(
        "Cleaner background removal",
        dest,
        probe,
        Some(1024 * 1024 * 1024),
        min,
    )
    .unwrap_err();
    assert_eq!(err.code, error_codes::NOT_ENOUGH_SPACE);
    assert!(err.message.contains("/tmp"), "{}", err.message);
    assert!(
        err.message.contains("Cleaner background removal"),
        "{}",
        err.message
    );
    assert!(
        err.cause.contains("matanyone"),
        "cause must name destination: {}",
        err.cause
    );
    assert!(err
        .suggested_action
        .as_deref()
        .is_some_and(|a| a.contains("3.0 GiB") && a.contains("/tmp")));
    assert_eq!(
        err.requirement.as_ref().map(|r| r.id.as_str()),
        Some("disk_space")
    );
}

#[test]
fn nearest_existing_probes_real_filesystem_for_nonexistent_destination() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("matte").join("matanyone");
    assert!(!nested.exists());
    assert!(
        require_destination_free_space("Background removal", Some(&nested), 1, None).is_ok(),
        "real tempdir should have at least 1 byte free"
    );
    let err =
        require_destination_free_space("Cleaner background removal", Some(&nested), u64::MAX, None)
            .unwrap_err();
    assert_eq!(err.code, error_codes::NOT_ENOUGH_SPACE);
    assert!(
        err.message.contains(&dir.path().display().to_string()),
        "must probe existing ancestor {}: {}",
        dir.path().display(),
        err.message
    );
}

#[cfg(unix)]
#[tokio::test]
async fn setup_verbs_check_destination_volume_even_when_tools_volume_has_space() {
    const CHILD: &str = "SHELLX_CUT_SETUP_DISK_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "doctor::setup_disk_tests::setup_verbs_check_destination_volume_even_when_tools_volume_has_space",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "child test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }

    use super::setup_disk::{TestFreeProbe, TEST_FREE_PROBE};
    use crate::dispatch::dispatch;
    use crate::state::AppState;
    use cut_core::Actor;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for stem in ["ffmpeg", "ffprobe"] {
        let p = bin.join(stem);
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n  *-filters*) printf ' .. ass V->V x\\n .. vidstabtransform V->V x\\n .S zscale V->V x\\n';;\n  *-encoders*) printf ' V....D libx265 x\\n V....D libvpx-vp9 x\\n V....D libsvtav1 x\\n';;\n  *) echo '{stem} version 9.0.0';;\nesac\n"
        );
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let fake_py = bin.join("python");
    std::fs::write(&fake_py, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake_py, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The background-removal check also wants its runner script next to the
    // chosen Python; without it the engine refuses a browsed model for that
    // reason, not for disk space.
    let runner = tmp.path().join("matte_runner.py");
    std::fs::write(&runner, "# test stand-in\n").unwrap();
    std::env::set_var("MATTE_RUNNER_SCRIPT", &runner);
    std::env::remove_var("MATTE_MODEL");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::env::set_var("HOME", tmp.path().join("home"));
    std::env::set_var("XDG_DATA_HOME", &data);
    std::env::set_var("SHELLX_CUT_HOME", tmp.path().join("state"));
    std::env::set_var("PATH", &bin);
    std::env::set_var("SHELLX_CUT_PYTHON", &fake_py);
    std::env::set_var("SHELLX_CUT_FFMPEG_AUTO", "0");
    std::env::set_var("SHELLX_CUT_FETCH_BASE_URL", "http://127.0.0.1:1");
    std::env::remove_var("SHELLX_CUT_FFMPEG");
    std::env::remove_var("SHELLX_CUT_FFPROBE");
    std::env::remove_var("SHELLX_CUT_PREPARED_RUNTIME_ROOT");

    let tools_dir = cut_media::toolpath::appdata_tools_dir().unwrap();
    let sidecar_dir = cut_perception::appdata_sidecar_dir().unwrap();
    let matte_dir = crate::matte::appdata_matte_dir().unwrap();
    let matanyone_dir = crate::matte::matanyone_dir().unwrap();
    std::fs::create_dir_all(&tools_dir).unwrap();
    std::fs::create_dir_all(&sidecar_dir).unwrap();
    std::fs::create_dir_all(&matte_dir).unwrap();
    std::fs::create_dir_all(&matanyone_dir).unwrap();

    // Simulate tools_dir having 100 GiB free, while matte/perception have tiny space.
    let probe: TestFreeProbe = Arc::new(move |p: &Path| {
        if p.starts_with(&matanyone_dir) {
            Some(500 * 1024 * 1024) // 500 MiB < 4 GiB
        } else if p.starts_with(&matte_dir) {
            Some(8 * 1024 * 1024) // 8 MiB < 32 MiB
        } else if p.starts_with(&sidecar_dir) {
            Some(500 * 1024 * 1024) // 500 MiB < 2 GiB
        } else {
            // Includes tools_dir and any parent paths: 100 GiB free.
            Some(100 * 1024 * 1024 * 1024)
        }
    });
    TEST_FREE_PROBE.with(|cell| *cell.borrow_mut() = Some(probe));

    let state = AppState::new();
    let actor = Actor::system();

    // 1. Standard matte (rvm) refuses on matte_dir even though tools_dir has 100 GiB.
    let r_rvm = dispatch(
        &state,
        "system.setup_matte",
        json!({"model": "rvm"}),
        actor.clone(),
    )
    .await;
    assert!(!r_rvm.ok, "rvm must refuse on low matte destination space");
    let e_rvm = r_rvm.error.unwrap();
    assert_eq!(e_rvm.code, error_codes::NOT_ENOUGH_SPACE);
    assert!(e_rvm.cause.contains("matte"), "{}", e_rvm.cause);

    // 2. Premium matte (matanyone) refuses on matanyone_dir even though tools_dir has 100 GiB.
    let r_prem = dispatch(
        &state,
        "system.setup_matte",
        json!({"model": "matanyone"}),
        actor.clone(),
    )
    .await;
    assert!(
        !r_prem.ok,
        "matanyone must refuse on low matanyone destination space"
    );
    let e_prem = r_prem.error.unwrap();
    assert_eq!(e_prem.code, error_codes::NOT_ENOUGH_SPACE);
    assert!(e_prem.cause.contains("matanyone"), "{}", e_prem.cause);

    // 3. Perception refuses on sidecar_dir even though tools_dir has 100 GiB.
    let r_perc = dispatch(&state, "system.setup_perception", json!({}), actor.clone()).await;
    assert!(
        !r_perc.ok,
        "perception must refuse on low perception destination space"
    );
    let e_perc = r_perc.error.unwrap();
    assert_eq!(e_perc.code, error_codes::NOT_ENOUGH_SPACE);
    assert!(e_perc.cause.contains("perception"), "{}", e_perc.cause);

    // 4. Browse-to-existing does NOT block on download space even when matte_dir is low:
    // nothing is downloaded, so the engine must not even look at the destination volume.
    let probed: Arc<std::sync::Mutex<Vec<std::path::PathBuf>>> = Arc::default();
    let probed_by_probe = probed.clone();
    let recording: TestFreeProbe = Arc::new(move |p: &Path| {
        probed_by_probe.lock().unwrap().push(p.to_path_buf());
        Some(8 * 1024 * 1024) // every volume looks full
    });
    TEST_FREE_PROBE.with(|cell| *cell.borrow_mut() = Some(recording));
    let browse_file = tmp.path().join("existing.onnx");
    std::fs::write(&browse_file, b"not-a-valid-onnx-model").unwrap();
    let r_browse = dispatch(
        &state,
        "system.setup_matte",
        json!({"model": "rvm", "path": browse_file}),
        actor.clone(),
    )
    .await;
    assert!(
        r_browse.ok,
        "browse-to-existing must not refuse (error: {:?})",
        r_browse.error
    );
    assert_eq!(r_browse.result.as_ref().unwrap()["source"], "browse");
    assert!(
        probed.lock().unwrap().is_empty(),
        "browse-to-existing must not measure free space: {:?}",
        probed.lock().unwrap()
    );

    // 5. Fetch ffmpeg refuses when tools_dir itself is low.
    let tools_dir2 = cut_media::toolpath::appdata_tools_dir().unwrap();
    let low_tools: TestFreeProbe = Arc::new(move |p: &Path| {
        if p.starts_with(&tools_dir2) {
            Some(100 * 1024 * 1024) // 100 MiB < 500 MiB
        } else {
            Some(100 * 1024 * 1024 * 1024)
        }
    });
    TEST_FREE_PROBE.with(|cell| *cell.borrow_mut() = Some(low_tools));
    if cut_media::tool_setup::builtin_ffmpeg_download_available() {
        let r_ff = dispatch(
            &state,
            "system.fetch_tool",
            json!({"tool": "ffmpeg"}),
            actor.clone(),
        )
        .await;
        assert!(!r_ff.ok, "ffmpeg fetch must refuse on low tools space");
        let e_ff = r_ff.error.unwrap();
        assert_eq!(e_ff.code, error_codes::NOT_ENOUGH_SPACE);
        assert!(e_ff.cause.contains("tools"), "{}", e_ff.cause);
    }

    // Confirm zero jobs were created by any of those refusals.
    let jobs = dispatch(&state, "jobs.list", json!({}), actor).await;
    let list = jobs.result.unwrap();
    assert!(
        list["jobs"].as_array().is_none_or(|j| j.is_empty()),
        "refused setups must create no jobs: {list}"
    );
}

/// Both the free and the total byte count come from the system call of the
/// running platform (`statvfs` on unix, `GetDiskFreeSpaceExW` on Windows).
#[test]
fn free_total_bytes_reads_a_real_folder_on_every_platform() {
    let dir = tempfile::tempdir().unwrap();
    let (free, total) = super::free_total_bytes(dir.path());
    let (free, total) = (free.expect("free bytes"), total.expect("total bytes"));
    assert!(free > 0, "a real folder has free space");
    assert!(
        total > 0 && free <= total,
        "free {free} must fit in total {total}"
    );
}

#[test]
fn a_folder_that_does_not_exist_yet_is_measured_on_its_nearest_existing_parent() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("a").join("b").join("c");
    assert_eq!(super::nearest_existing(&nested), dir.path());
    let (free_nested, _) = super::free_total_bytes(&super::nearest_existing(&nested));
    let (free_parent, _) = super::free_total_bytes(dir.path());
    assert!(free_nested.is_some_and(|f| f > 0));
    assert!(free_parent.is_some());
}
