use super::permissions::{
    read_state_at, set_enabled_at, state_path_with, PermissionState, PermissionStateProblem,
};
use super::{PluginAccess, BUILTIN_PLUGINS};
use std::fs;
use std::path::PathBuf;

#[test]
fn missing_state_defaults_to_all_builtins_enabled() {
    let temp = tempfile::tempdir().unwrap();
    let state = read_state_at(&temp.path().join("plugins.json"));
    assert_eq!(state.access("openverse-assets"), PluginAccess::Enabled);
    assert_eq!(state.status_json()["status"], "ready");
}

#[test]
fn corrupt_state_blocks_all_plugins_and_advertises_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("plugins.json");
    fs::write(&path, r#"{"disabled":["openverse-assets""#).unwrap();

    let state = read_state_at(&path);
    assert_eq!(
        state,
        PermissionState::Blocked(PermissionStateProblem::Corrupt)
    );
    for plugin in BUILTIN_PLUGINS {
        assert_eq!(
            state.access(plugin.name),
            PluginAccess::Blocked(PermissionStateProblem::Corrupt)
        );
    }
    assert_eq!(state.status_json()["status"], "corrupt");
    assert!(state.status_json()["recovery"]
        .as_str()
        .unwrap()
        .contains("plugins.enable"));
}

#[test]
fn malformed_but_parseable_state_is_also_corrupt() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("plugins.json");
    fs::write(&path, r#"{"disabled":["unknown-plugin"]}"#).unwrap();

    let state = read_state_at(&path);
    assert_eq!(
        state,
        PermissionState::Blocked(PermissionStateProblem::Corrupt)
    );
}

#[test]
fn explicit_enable_repairs_corruption_without_granting_other_plugins() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("plugins.json");
    fs::write(&path, "not json").unwrap();

    let update = set_enabled_at(&path, "openverse-assets", true).unwrap();
    assert!(update.recovered);
    let state = read_state_at(&path);
    assert_eq!(state.access("openverse-assets"), PluginAccess::Enabled);
    assert_eq!(state.access("matte-runtime"), PluginAccess::Disabled);
    assert_eq!(state.status_json()["status"], "ready");
}

#[test]
fn atomic_write_replaces_an_existing_complete_state_without_temp_residue() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("plugins.json");
    fs::write(&path, r#"{"disabled":["openverse-assets"]}"#).unwrap();

    let update = set_enabled_at(&path, "matte-runtime", false).unwrap();
    assert!(!update.recovered);
    let state = read_state_at(&path);
    assert_eq!(state.access("openverse-assets"), PluginAccess::Disabled);
    assert_eq!(state.access("matte-runtime"), PluginAccess::Disabled);
    let leftovers = fs::read_dir(temp.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        .count();
    assert_eq!(leftovers, 0, "atomic replacement must clean its temp file");
}

#[test]
fn failed_replacement_keeps_the_existing_target_and_cleans_its_temp_file() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("plugins.json");
    fs::create_dir(&path).unwrap();

    assert!(set_enabled_at(&path, "openverse-assets", true).is_err());
    assert!(
        path.is_dir(),
        "failed rename must not replace the existing target"
    );
    let leftovers = fs::read_dir(temp.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        .count();
    assert_eq!(leftovers, 0, "failed replacement must clean its temp file");
}

#[test]
fn concurrent_updates_keep_both_explicit_disables() {
    let temp = tempfile::tempdir().unwrap();
    let path_a = temp.path().join("plugins.json");
    let path_b = path_a.clone();
    let first = std::thread::spawn(move || set_enabled_at(&path_a, "openverse-assets", false));
    let second = std::thread::spawn(move || set_enabled_at(&path_b, "matte-runtime", false));
    first.join().unwrap().unwrap();
    second.join().unwrap().unwrap();

    let state = read_state_at(&temp.path().join("plugins.json"));
    assert_eq!(state.access("openverse-assets"), PluginAccess::Disabled);
    assert_eq!(state.access("matte-runtime"), PluginAccess::Disabled);
}

#[test]
fn state_path_moves_with_shellx_cut_home_and_keeps_default_when_unset() {
    let custom = PathBuf::from("/custom/cut-home");
    let sidecar = PathBuf::from("/default/appdata/ShellX Cut/perception");
    assert_eq!(
        state_path_with(Some(custom.clone()), Some(sidecar.clone())),
        Some(custom.join("plugins.json"))
    );
    assert_eq!(
        state_path_with(None, Some(sidecar)),
        Some(PathBuf::from("/default/appdata/ShellX Cut/plugins.json"))
    );
}

#[test]
fn shellx_cut_home_moves_plugin_permissions_file() {
    const FIXTURE: &str = "CUT_PLUGIN_PERM_HOME_FIXTURE";
    if let Some(root) = std::env::var_os(FIXTURE) {
        let root = PathBuf::from(root);
        let custom_home = root.join("custom-home");
        let default_root = root.join("default-root");
        super::set_enabled("openverse-assets", false).unwrap();
        assert_eq!(super::access("openverse-assets"), PluginAccess::Disabled);
        assert!(
            custom_home.join("plugins.json").is_file(),
            "expected plugins.json in SHELLX_CUT_HOME {}",
            custom_home.display()
        );
        let default_plugins = [
            default_root.join("localappdata/ShellX Cut/plugins.json"),
            default_root.join("xdg/shellx-cut/plugins.json"),
            default_root.join("home/Library/Application Support/ShellX Cut/plugins.json"),
            default_root.join("home/.local/share/shellx-cut/plugins.json"),
        ];
        for path in default_plugins {
            assert!(
                !path.exists(),
                "default app-data plugins.json must stay untouched at {}",
                path.display()
            );
        }
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let custom_home = temp.path().join("custom-home");
    let default_root = temp.path().join("default-root");
    fs::create_dir_all(&custom_home).unwrap();
    fs::create_dir_all(default_root.join("localappdata")).unwrap();
    fs::create_dir_all(default_root.join("xdg")).unwrap();
    fs::create_dir_all(default_root.join("home")).unwrap();

    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "plugins::permissions_tests::shellx_cut_home_moves_plugin_permissions_file",
        ])
        .env(FIXTURE, temp.path())
        .env("SHELLX_CUT_HOME", &custom_home)
        .env("LOCALAPPDATA", default_root.join("localappdata"))
        .env("XDG_DATA_HOME", default_root.join("xdg"))
        .env("HOME", default_root.join("home"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
