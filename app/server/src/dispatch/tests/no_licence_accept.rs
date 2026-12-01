#[cfg(unix)]
#[tokio::test]
async fn setup_matte_matanyone_starts_without_accept_noncommercial_and_ignores_legacy_flag() {
    use super::test_actor;
    use crate::dispatch::dispatch;
    use crate::state::AppState;
    use serde_json::json;

    const CHILD: &str = "CUT_NO_LICENCE_MATANYONE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "dispatch::tests::system_tools::no_licence_accept::setup_matte_matanyone_starts_without_accept_noncommercial_and_ignores_legacy_flag",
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

    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for stem in ["ffmpeg", "ffprobe"] {
        let p = bin.join(stem);
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n  *-filters*) printf ' .. ass V->V x\\n';;\n  *-encoders*) printf ' V....D libx265 x\\n';;\n  *) echo '{stem} version 9.0.0';;\nesac\n"
        );
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let uv = bin.join("uv");
    std::fs::write(&uv, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&uv, std::fs::Permissions::from_mode(0o755)).unwrap();

    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::env::set_var("HOME", tmp.path().join("home"));
    std::env::set_var("XDG_DATA_HOME", &data);
    std::env::set_var("SHELLX_CUT_HOME", tmp.path().join("state"));
    std::env::set_var("PATH", &bin);
    std::env::set_var("SHELLX_CUT_FFMPEG_AUTO", "0");
    std::env::set_var("SHELLX_CUT_FETCH_BASE_URL", "http://127.0.0.1:1");
    std::env::set_var(crate::perception_setup::ENV_UV, &uv);
    std::env::remove_var("SHELLX_CUT_FFMPEG");
    std::env::remove_var("SHELLX_CUT_FFPROBE");
    std::env::remove_var("SHELLX_CUT_PREPARED_RUNTIME_ROOT");

    let state = AppState::new();
    for args in [
        json!({"model": "matanyone"}),
        json!({"model": "matanyone", "accept_noncommercial": false}),
        json!({"model": "matanyone", "accept_noncommercial": true}),
    ] {
        let r = dispatch(&state, "system.setup_matte", args.clone(), test_actor()).await;
        assert!(
            r.ok,
            "system.setup_matte({args}) must start job without acceptance: {:?}",
            r.error
        );
        let job_id = r.result.unwrap()["job_id"].as_str().unwrap().to_string();
        assert!(!job_id.is_empty());
        for _ in 0..100 {
            let j = state.jobs.get(&job_id).unwrap();
            if matches!(
                j.state,
                crate::jobs::JobState::Done | crate::jobs::JobState::Failed
            ) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    let doc = dispatch(&state, "system.doctor", json!({}), test_actor()).await;
    assert!(doc.ok, "{:?}", doc.error);
    let rep = doc.result.unwrap();
    let prem = rep["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "matte_premium")
        .unwrap();
    let lic = prem["details"]["license"].as_str().unwrap_or("");
    assert!(lic.contains("S-Lab License 1.0"), "license={lic}");
    assert!(!lic.contains("NTU"), "license must drop NTU: {lic}");
    if let Some(hint) = prem["hint"].as_str() {
        assert!(
            !hint.contains("accept_noncommercial"),
            "hint must not name accept_noncommercial: {hint}"
        );
        assert!(!hint.contains("NTU"), "hint must drop NTU: {hint}");
    }
    let chosen_action = crate::doctor::chosen_ffmpeg::agent_action_for(true);
    assert!(
        chosen_action.contains("system.fetch_tool"),
        "{chosen_action}"
    );
    assert!(
        !chosen_action.contains("accept_license"),
        "chosen_ffmpeg action must not name accept_license: {chosen_action}"
    );
}
