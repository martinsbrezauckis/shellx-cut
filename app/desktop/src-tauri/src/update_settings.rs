//! Persisted desktop-shell preferences for the launch-time updater.
//!
//! The updater runs before the engine-served UI can participate, so this one
//! boolean belongs to the native shell rather than project state or the public
//! Cut verb registry. The remote UI receives only two narrow app commands:
//! read the preference and replace it with an explicit boolean.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use tauri::Manager;

const SETTINGS_SCHEMA: &str = "shellx-cut/update-preferences/1";
const SETTINGS_FILE: &str = "update-preferences.json";
static NEXT_WRITE: AtomicU64 = AtomicU64::new(0);

/// Replace a saved preference only after the new file is fully written. Keep
/// the temporary file beside the destination so rename stays on one volume.
pub(crate) fn write_preference_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_preference_with(path, bytes, |from, to| std::fs::rename(from, to))
}

pub(crate) fn write_preference_with(
    path: &Path,
    bytes: &[u8],
    replace: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    write_preference_with_ids(path, bytes, replace, || {
        NEXT_WRITE.fetch_add(1, Ordering::Relaxed)
    })
}

fn write_preference_with_ids(
    path: &Path,
    bytes: &[u8],
    replace: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
    mut next_id: impl FnMut() -> u64,
) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing preference folder"))?;
    std::fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("missing preference filename"))?;
    // A previous process may have left a file with the same name. Only a
    // successful create_new grants ownership of a temporary file to clean up.
    let mut created = None;
    for _ in 0..16 {
        let temporary = parent.join(format!(
            ".{}.{}.{:x}.tmp",
            name.to_string_lossy(),
            std::process::id(),
            next_id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => {
                created = Some((temporary, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    let (temporary, mut file) = created.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "no free preference temporary filename",
        )
    })?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| replace(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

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

/// A non-desktop build cannot check the release feed. Every desktop build,
/// including Linux deb/rpm's link-only offer, supports this preference.
const UNSUPPORTED_REASON: &str = "Update checks are unavailable in this build.";
const UNSUPPORTED_SET: &str = "Automatic update checks cannot be set in this build.";

pub(crate) fn check_on_launch(app: &tauri::AppHandle) -> bool {
    crate::update_state::PLATFORM_SUPPORTED
        && settings_path(app)
            .map(|path| read_check_on_launch(&path))
            .unwrap_or(true)
}

/// The preference as this build answers it. An unsupported build reads as off.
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

/// Save the preference; refused with the file untouched on an unsupported build.
fn store_preference(
    supported: bool,
    path: &Path,
    check_on_launch: bool,
) -> Result<serde_json::Value, String> {
    if !supported {
        return Err(UNSUPPORTED_SET.into());
    }
    let bytes = serde_json::to_vec_pretty(&StoredUpdatePreferences {
        schema: SETTINGS_SCHEMA.to_string(),
        check_on_launch,
    })
    .map_err(|error| format!("could not encode update preference: {error}"))?;
    write_preference_atomically(path, &bytes)
        .map_err(|error| format!("could not save update preference: {error}"))?;
    Ok(preference_reply(true, read_check_on_launch(path)))
}

#[cfg(test)]
mod tests;
