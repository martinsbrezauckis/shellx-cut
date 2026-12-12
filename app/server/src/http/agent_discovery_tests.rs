use super::*;
use std::path::{Path, PathBuf};

const CHILD_ENV: &str = "SHELLX_CUT_TEST_AGENT_DISCOVERY_CHILD";

fn link_or_copy_exe(src: &Path, dst: &Path) {
    if std::fs::hard_link(src, dst).is_err() {
        std::fs::copy(src, dst).expect("copy test executable");
    }
}

fn spawn_agent_info_from(
    exe: &Path,
    appimage: Option<&Path>,
    appdir: Option<&Path>,
) -> serde_json::Value {
    let mut command = std::process::Command::new(exe);
    command
        .arg("--exact")
        .arg("http::agent_discovery_tests::child_emit_agent_info")
        .arg("--nocapture")
        .env(CHILD_ENV, "1");
    match appimage {
        Some(path) => {
            command.env("APPIMAGE", path);
        }
        None => {
            command.env_remove("APPIMAGE");
        }
    }
    match appdir {
        Some(path) => {
            command.env("APPDIR", path);
        }
        None => {
            command.env_remove("APPDIR");
        }
    }
    let output = command.output().expect("run child agent_info probe");
    assert!(
        output.status.success(),
        "child probe failed: status={:?}\nstdout={}\nstderr={}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    let line = stdout
        .lines()
        .find_map(|line| line.strip_prefix("AGENT_INFO_JSON:"))
        .unwrap_or_else(|| panic!("missing AGENT_INFO_JSON line in stdout:\n{stdout}"));
    serde_json::from_str(line).expect("valid agent info JSON")
}

#[test]
fn child_emit_agent_info() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let response = rt.block_on(get_agent_info(
        State(AppState::new()),
        Query(AgentInfoQuery::default()),
        None,
    ));
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let bytes = rt
        .block_on(axum::body::to_bytes(response.into_body(), 64 * 1024))
        .expect("read body");
    let body = String::from_utf8(bytes.to_vec()).expect("utf8 body");
    println!("AGENT_INFO_JSON:{body}");
}

struct AppImageLayout {
    _root: tempfile::TempDir,
    image: PathBuf,
    mount: PathBuf,
    mounted_exe: PathBuf,
    outside_dir: PathBuf,
    inside_image: PathBuf,
}

impl AppImageLayout {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let apps = root.path().join("apps");
        let mount = root.path().join(".mount_CutAgentApi");
        let mounted_exe = mount
            .join("usr/bin")
            .join(format!("cutd{}", std::env::consts::EXE_SUFFIX));
        let image = apps.join("ShellX-Cut.AppImage");
        let inside_image = mount.join("ShellX-Cut.AppImage");
        let outside_dir = root.path().join("outside");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(mounted_exe.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(&image, b"appimage-bytes").unwrap();
        std::fs::write(&inside_image, b"inside-mount-bytes").unwrap();
        let self_exe = std::env::current_exe().expect("current_exe");
        link_or_copy_exe(&self_exe, &mounted_exe);
        Self {
            _root: root,
            image,
            mount,
            mounted_exe,
            outside_dir,
            inside_image,
        }
    }
}

fn without_volatile_ids(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(obj) = value.as_object_mut() {
        obj.remove("process_id");
        obj.remove("instance");
    }
    value
}

#[test]
fn get_agent_info_uses_validated_appimage_on_linux_and_keeps_fallback_otherwise() {
    let layout = AppImageLayout::new();
    let mounted_exe_canon = std::fs::canonicalize(&layout.mounted_exe).unwrap();

    // Baseline (absent APPIMAGE/APPDIR) reports the running binary path.
    let baseline = spawn_agent_info_from(&layout.mounted_exe, None, None);
    let baseline_exe = baseline["runtime"]["executable"]
        .as_str()
        .expect("baseline executable string");
    assert_eq!(
        std::fs::canonicalize(baseline_exe).unwrap(),
        mounted_exe_canon
    );
    assert_eq!(baseline["runtime"]["mcp_proxy"]["command"], baseline_exe);
    assert_eq!(
        baseline["runtime"]["mcp_proxy"]["args"],
        serde_json::json!(["mcp"])
    );
    assert_eq!(
        baseline["runtime"]["standalone"],
        serde_json::json!({
            "command": baseline_exe,
            "args": ["mcp", "--standalone"],
            "advanced_only": true,
            "warning": "refused while a Cut engine is running; standalone owns separate state"
        })
    );
    assert_eq!(
        baseline["mcp_client_config"]["mcpServers"]["shellx-cut"]["command"],
        baseline_exe
    );
    assert_eq!(
        baseline["mcp_client_config"]["mcpServers"]["shellx-cut"]["args"],
        serde_json::json!(["mcp"])
    );

    // Valid APPIMAGE + APPDIR containing current_exe: Linux reports APPIMAGE
    // for proxy commands and marks standalone unavailable (AppRun only runs
    // `cutd mcp` proxy mode), while non-Linux remains byte-identical to baseline.
    let with_valid = spawn_agent_info_from(
        &layout.mounted_exe,
        Some(&layout.image),
        Some(&layout.mount),
    );
    if cfg!(target_os = "linux") {
        let image_str = layout.image.to_string_lossy().into_owned();
        let expected_reason = "the AppImage starts only the proxy (`<AppImage> mcp`); standalone needs a .deb/.rpm install or the engine binary";
        assert_eq!(with_valid["runtime"]["executable"], image_str);
        assert_eq!(with_valid["runtime"]["mcp_proxy"]["command"], image_str);
        assert_eq!(
            with_valid["runtime"]["mcp_proxy"]["args"],
            serde_json::json!(["mcp"])
        );
        assert_eq!(
            with_valid["runtime"]["standalone"],
            serde_json::json!({
                "available": false,
                "command": serde_json::Value::Null,
                "args": [],
                "advanced_only": true,
                "reason": expected_reason,
                "warning": expected_reason
            })
        );
        assert_eq!(
            with_valid["mcp_client_config"]["mcpServers"]["shellx-cut"]["command"],
            image_str
        );
        assert_eq!(
            with_valid["mcp_client_config"]["mcpServers"]["shellx-cut"]["args"],
            serde_json::json!(["mcp"])
        );
    } else {
        assert_eq!(
            without_volatile_ids(with_valid),
            without_volatile_ids(baseline.clone())
        );
    }

    // Invalid cases must all fall back to current_exe() and produce the exact baseline answer.
    let missing = layout.outside_dir.join("missing.AppImage");
    let relative = Path::new("ShellX-Cut.AppImage");
    let invalid_cases: Vec<(Option<&Path>, Option<&Path>, &str)> = vec![
        (Some(&layout.image), None, "missing APPDIR"),
        (None, Some(&layout.mount), "missing APPIMAGE"),
        (
            Some(&layout.image),
            Some(&layout.outside_dir),
            "APPDIR does not contain current_exe",
        ),
        (
            Some(&missing),
            Some(&layout.mount),
            "APPIMAGE does not exist",
        ),
        (
            Some(&layout.outside_dir),
            Some(&layout.mount),
            "APPIMAGE is a directory",
        ),
        (
            Some(relative),
            Some(&layout.mount),
            "APPIMAGE is a relative path",
        ),
        (
            Some(&layout.inside_image),
            Some(&layout.mount),
            "APPIMAGE points inside APPDIR",
        ),
    ];
    for (image, appdir, label) in invalid_cases {
        let info = spawn_agent_info_from(&layout.mounted_exe, image, appdir);
        assert_eq!(
            without_volatile_ids(info),
            without_volatile_ids(baseline.clone()),
            "case: {label}"
        );
    }

    #[cfg(unix)]
    {
        let symlink_image = layout.outside_dir.join("link.AppImage");
        std::os::unix::fs::symlink(&layout.image, &symlink_image).unwrap();
        let info = spawn_agent_info_from(
            &layout.mounted_exe,
            Some(&symlink_image),
            Some(&layout.mount),
        );
        assert_eq!(
            without_volatile_ids(info),
            without_volatile_ids(baseline.clone()),
            "case: APPIMAGE is a symlink"
        );
    }
}
