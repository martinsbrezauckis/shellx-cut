//! Persisted desktop-shell preferences for the launch-time updater.
//!
//! The updater runs before the engine-served UI can participate, so this one
//! boolean belongs to the native shell rather than project state or the public
//! Cut verb registry. The remote UI receives only two narrow app commands:
//! read the preference and replace it with an explicit boolean.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::Manager;

const SETTINGS_SCHEMA: &str = "shellx-cut/update-preferences/1";
const SETTINGS_FILE: &str = "update-preferences.json";

#[derive(Debug, Deserialize, Serialize)]
struct StoredUpdatePreferences {
    schema: String,
    check_on_launch: bool,
}

fn parse_check_on_launch(bytes: &[u8]) -> bool {
    serde_json::from_slice::<StoredUpdatePreferences>(bytes)
        .ok()
        .filter(|stored| stored.schema == SETTINGS_SCHEMA)
        .map(|stored| stored.check_on_launch)
        // Preserve the long-standing behavior for a first launch, an older
        // install, or a damaged preference file. The UI discloses this default.
        .unwrap_or(true)
}

fn read_check_on_launch(path: &Path) -> bool {
    std::fs::read(path)
        .map(|bytes| parse_check_on_launch(&bytes))
        .unwrap_or(true)
}

fn settings_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    resolve_settings_path(|| {
        app.path()
            .app_config_dir()
            .map_err(|error| format!("could not resolve app settings: {error}"))
    })
}

fn resolve_settings_path(
    app_config_dir: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<PathBuf, String> {
    settings_path_with(
        std::env::var_os("SHELLX_CUT_HOME").as_deref(),
        app_config_dir,
    )
}

fn settings_path_with(
    cut_home: Option<&std::ffi::OsStr>,
    app_config_dir: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<PathBuf, String> {
    if let Some(home) = cut_home.filter(|home| !home.is_empty()) {
        return Ok(PathBuf::from(home).join(SETTINGS_FILE));
    }
    app_config_dir().map(|dir| dir.join(SETTINGS_FILE))
}

/// Where this shell makes no update request (Linux: deb/rpm packages), the
/// preference reads as off and not applicable, and setting it is refused
/// without touching the stored file.
const UNSUPPORTED_REASON: &str =
    "This app makes no update checks on Linux: it is updated through your package manager.";
const UNSUPPORTED_SET: &str = "Automatic update checks cannot be set in the Linux app: it makes no update checks and is updated through your package manager (deb or rpm). Update ShellX Cut with your package manager.";

pub(crate) fn check_on_launch(app: &tauri::AppHandle) -> bool {
    crate::update_state::PLATFORM_SUPPORTED
        && settings_path(app)
            .map(|path| read_check_on_launch(&path))
            .unwrap_or(true)
}

/// The preference as this system answers it. Windows and macOS keep their
/// reply; an unsupported system reads as off, says so, and says why.
fn preference_reply(supported: bool, stored: bool) -> serde_json::Value {
    if supported {
        serde_json::json!({
            "schema": SETTINGS_SCHEMA,
            "check_on_launch": stored,
        })
    } else {
        serde_json::json!({
            "schema": SETTINGS_SCHEMA,
            "check_on_launch": false,
            "supported": false,
            "reason": UNSUPPORTED_REASON,
        })
    }
}

#[tauri::command]
pub(crate) fn get_update_preferences(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    Ok(preference_reply(
        crate::update_state::PLATFORM_SUPPORTED,
        check_on_launch(&app),
    ))
}

#[tauri::command]
pub(crate) fn set_update_preferences(
    app: tauri::AppHandle,
    check_on_launch: bool,
) -> Result<serde_json::Value, String> {
    let path = settings_path(&app)?;
    store_preference(
        crate::update_state::PLATFORM_SUPPORTED,
        &path,
        check_on_launch,
    )
}

/// Save the preference; refused, with the file untouched, where this shell
/// makes no update checks.
fn store_preference(
    supported: bool,
    path: &Path,
    check_on_launch: bool,
) -> Result<serde_json::Value, String> {
    if !supported {
        return Err(UNSUPPORTED_SET.into());
    }
    let parent = path
        .parent()
        .ok_or_else(|| "could not resolve app settings folder".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("could not create app settings folder: {error}"))?;
    let bytes = serde_json::to_vec_pretty(&StoredUpdatePreferences {
        schema: SETTINGS_SCHEMA.to_string(),
        check_on_launch,
    })
    .map_err(|error| format!("could not encode update preference: {error}"))?;
    std::fs::write(path, bytes)
        .map_err(|error| format!("could not save update preference: {error}"))?;
    Ok(preference_reply(true, read_check_on_launch(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_launch_check_modes_round_trip_through_the_parser() {
        for enabled in [true, false] {
            let bytes = serde_json::to_vec(&StoredUpdatePreferences {
                schema: SETTINGS_SCHEMA.to_string(),
                check_on_launch: enabled,
            })
            .unwrap();
            assert_eq!(parse_check_on_launch(&bytes), enabled);
        }
    }

    #[test]
    fn absent_malformed_or_wrong_schema_preferences_keep_the_disclosed_default() {
        assert!(read_check_on_launch(Path::new(
            "definitely-not-a-real-update-pref.json"
        )));
        assert!(parse_check_on_launch(b"not json"));
        assert!(parse_check_on_launch(
            br#"{"schema":"shellx-cut/update-preferences/0","check_on_launch":false}"#
        ));
    }

    #[test]
    fn without_update_checks_the_preference_reads_off_and_cannot_be_set() {
        // A stored "on" (for example copied from another system) reads as off.
        let reply = preference_reply(false, true);
        assert_eq!(reply["check_on_launch"], false);
        assert_eq!(reply["supported"], false);
        assert!(reply["reason"]
            .as_str()
            .unwrap()
            .contains("package manager"));
        let dir = scratch("unsupported");
        let path = dir.join(SETTINGS_FILE);
        let stored = br#"{"schema":"shellx-cut/update-preferences/1","check_on_launch":true}"#;
        std::fs::write(&path, stored).unwrap();
        for value in [true, false] {
            let error = store_preference(false, &path, value).unwrap_err();
            assert!(
                error.contains("cannot be set") && error.contains("package manager"),
                "{error}"
            );
            assert_eq!(
                std::fs::read(&path).unwrap(),
                stored,
                "the stored file stays as it was"
            );
        }
        assert!(store_preference(false, &dir.join("absent.json"), true).is_err());
        assert!(!dir.join("absent.json").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn where_updates_are_supported_the_preference_is_unchanged() {
        let reply = preference_reply(true, false);
        assert_eq!(
            reply,
            serde_json::json!({"schema": SETTINGS_SCHEMA, "check_on_launch": false})
        );
        let dir = scratch("supported");
        let path = dir.join("config").join(SETTINGS_FILE);
        for value in [false, true] {
            let saved = store_preference(true, &path, value).unwrap();
            assert_eq!(saved["check_on_launch"], value);
            assert!(saved.get("supported").is_none());
            assert_eq!(read_check_on_launch(&path), value);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("scut-update-pref-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn shellx_cut_home_moves_update_preferences_path() {
        const FIXTURE: &str = "CUT_UPDATE_PREF_HOME_FIXTURE";
        if let Some(root) = std::env::var_os(FIXTURE) {
            let root = PathBuf::from(root);
            let custom_home = root.join("custom-home");
            let default_config = root.join("default-config");
            let resolved = resolve_settings_path(|| Ok(default_config.clone())).unwrap();
            assert_eq!(resolved, custom_home.join(SETTINGS_FILE));
            let saved = store_preference(true, &resolved, false).unwrap();
            assert_eq!(saved["check_on_launch"], false);
            assert!(!read_check_on_launch(&resolved));
            assert!(!default_config.join(SETTINGS_FILE).exists());
            return;
        }

        let dir = scratch("cut-home");
        let custom_home = dir.join("custom-home");
        std::fs::create_dir_all(&custom_home).unwrap();
        let result = crate::spawn_gate::output(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "update_settings::tests::shellx_cut_home_moves_update_preferences_path",
                ])
                .env(FIXTURE, &dir)
                .env("SHELLX_CUT_HOME", &custom_home),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[test]
    fn settings_path_falls_back_when_shellx_cut_home_is_unset_or_empty() {
        let default_dir = PathBuf::from("/default/app-config");
        assert_eq!(
            settings_path_with(None, || Ok(default_dir.clone())).unwrap(),
            default_dir.join(SETTINGS_FILE)
        );
        assert_eq!(
            settings_path_with(Some(std::ffi::OsStr::new("")), || Ok(default_dir.clone())).unwrap(),
            default_dir.join(SETTINGS_FILE)
        );
        assert_eq!(
            settings_path_with(Some(std::ffi::OsStr::new("/custom/cut-home")), || Err(
                "missing config".to_string()
            ))
            .unwrap(),
            PathBuf::from("/custom/cut-home").join(SETTINGS_FILE)
        );
        assert!(settings_path_with(None, || Err("missing config".to_string())).is_err());
    }
}
