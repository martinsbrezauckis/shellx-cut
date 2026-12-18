//! Identity-bound source-file reveal for the desktop shell.
//!
//! The webview supplies only an asset id. The shell obtains the current project
//! snapshot from cutd, resolves that id in the authoritative asset registry,
//! and only then asks the platform file manager to reveal the file. No renderer
//! path, URL, receipt, or arbitrary caller-supplied location is accepted.

use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SourceRevealReply {
    LaunchRequested { message: String },
    Refused { message: String },
}

impl SourceRevealReply {
    pub fn refused(message: impl Into<String>) -> Self {
        Self::Refused {
            message: message.into(),
        }
    }
}

/// Resolve only an exact entry from a `project.state` result. This intentionally
/// has no path parameter: the source path is server-owned project data, never a
/// renderer authority.
pub fn registered_source_path(
    project: &Value,
    asset_id: &str,
) -> Result<PathBuf, SourceRevealReply> {
    if asset_id.trim().is_empty() {
        return Err(SourceRevealReply::refused(
            "Choose a registered source before revealing its file",
        ));
    }
    let path = project
        .get("assets")
        .and_then(Value::as_object)
        .and_then(|assets| assets.get(asset_id))
        .and_then(|asset| asset.get("path"))
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| {
            SourceRevealReply::refused("This source is no longer registered in the open project")
        })?;
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(SourceRevealReply::refused(
            "The registered source does not have a local file location to reveal",
        ));
    }
    Ok(path)
}

fn require_regular_file(path: &Path) -> Result<(), SourceRevealReply> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        _ => Err(SourceRevealReply::refused(
            "The registered source file is offline or is not a local file",
        )),
    }
}

#[cfg(target_os = "linux")]
const REVEAL_REFUSED: &str = "The desktop file manager could not reveal the registered source; \
    revealing needs xdg-open (package xdg-utils: sudo apt install xdg-utils, or sudo dnf install xdg-utils)";
#[cfg(windows)]
const REVEAL_REFUSED: &str = "The desktop file manager could not reveal the registered source; \
    open the file's folder directly in File Explorer";
#[cfg(target_os = "macos")]
const REVEAL_REFUSED: &str = "The desktop file manager could not reveal the registered source; \
    open the file's folder directly in Finder";
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
const REVEAL_REFUSED: &str = "The desktop file manager could not reveal the registered source; \
    open the file's folder in your system file manager";

/// Ask the platform's file manager to show the resolved file. A successful
/// spawn means the OS accepted the hand-off, not that the file manager opened
/// or selected a row (Explorer can also exit 1 on success, and Linux file
/// managers vary on row preselection).
pub fn reveal_registered_source(project: &Value, asset_id: &str) -> SourceRevealReply {
    let path = match registered_source_path(project, asset_id) {
        Ok(path) => path,
        Err(reply) => return reply,
    };
    if let Err(reply) = require_regular_file(&path) {
        return reply;
    }

    let result = reveal_in_file_manager(&path);
    match result {
        Ok(message) => SourceRevealReply::LaunchRequested {
            message: message.to_string(),
        },
        Err(()) => SourceRevealReply::refused(REVEAL_REFUSED),
    }
}

#[cfg(windows)]
fn reveal_in_file_manager(path: &Path) -> Result<&'static str, ()> {
    crate::spawn_gate::spawn(Command::new("explorer.exe").args(windows_reveal_args(path)))
        .map(|_| "File manager launch requested for the registered source file in File Explorer.")
        .map_err(|_| ())
}

/// Keep Explorer's exact two-argument `/select, <path>` contract inspectable
/// in source tests even when those tests run on a non-Windows build host.
#[cfg(any(windows, test))]
fn windows_reveal_args(path: &Path) -> Vec<std::ffi::OsString> {
    vec![
        std::ffi::OsString::from("/select,"),
        path.as_os_str().to_owned(),
    ]
}

#[cfg(target_os = "macos")]
fn reveal_in_file_manager(path: &Path) -> Result<&'static str, ()> {
    crate::spawn_gate::spawn(Command::new("open").arg("-R").arg(path))
        .map(|_| "File manager launch requested for the registered source file in Finder.")
        .map_err(|_| ())
}

#[cfg(target_os = "linux")]
fn reveal_in_file_manager(path: &Path) -> Result<&'static str, ()> {
    let parent = path.parent().ok_or(())?;
    crate::spawn_gate::spawn(Command::new("xdg-open").arg(parent))
        .map(|_| "File manager launch requested for the registered source folder; this Linux file manager may not preselect the file.")
        .map_err(|_| ())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn reveal_in_file_manager(_path: &Path) -> Result<&'static str, ()> {
    Err(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn resolves_only_the_exact_registered_asset_and_refuses_missing_identity() {
        let root = std::env::temp_dir().join(format!(
            "shellx-cut-source-reveal-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("registered.mp4");
        fs::write(&source, b"fixture").unwrap();
        let project = serde_json::json!({
            "assets": {
                "asset-registered": { "path": source },
                "asset-folder": { "path": root }
            }
        });

        assert_eq!(
            registered_source_path(&project, "asset-registered").unwrap(),
            source,
            "only the server-returned asset entry supplies a path",
        );
        assert_eq!(
            reveal_registered_source(&project, "missing"),
            SourceRevealReply::refused("This source is no longer registered in the open project"),
            "an arbitrary caller identity never becomes a path",
        );
        assert_eq!(
            reveal_registered_source(&project, "asset-folder"),
            SourceRevealReply::refused(
                "The registered source file is offline or is not a local file"
            ),
            "registered directories are not passed to a file-manager reveal",
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reply_serializes_as_the_documented_tauri_invoke_shape() {
        assert_eq!(
            serde_json::to_value(SourceRevealReply::LaunchRequested {
                message:
                    "File manager launch requested for the registered source file in File Explorer."
                        .to_string(),
            })
            .unwrap(),
            serde_json::json!({
                "status": "launch_requested",
                "message": "File manager launch requested for the registered source file in File Explorer.",
            }),
        );
        assert_eq!(
            serde_json::to_value(SourceRevealReply::refused("offline")).unwrap(),
            serde_json::json!({ "status": "refused", "message": "offline" }),
        );
    }

    #[test]
    fn explorer_uses_the_select_comma_argument_before_the_registered_file() {
        let path = Path::new("C:\\Cut Fixtures\\registered.mp4");
        let args = windows_reveal_args(path);
        assert_eq!(
            args,
            vec![
                std::ffi::OsString::from("/select,"),
                path.as_os_str().to_owned(),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn file_manager_start_only_reports_launch_requested() {
        use std::os::unix::fs::PermissionsExt;

        const FIXTURE: &str = "CUT_SOURCE_REVEAL_OPENER_FIXTURE";
        if let Some(dir) = std::env::var_os(FIXTURE) {
            let dir = PathBuf::from(dir);
            let source = dir.join("registered.mp4");
            let project = serde_json::json!({
                "assets": {
                    "asset-registered": { "path": source },
                }
            });
            let reply = reveal_registered_source(&project, "asset-registered");
            let json = serde_json::to_value(&reply).unwrap();
            assert_eq!(json["status"], "launch_requested", "reply={json}");
            let message = json["message"].as_str().unwrap_or("");
            assert!(
                message.contains("File manager launch requested"),
                "expected launch-requested wording, got: {message}"
            );
            return;
        }

        let dir = std::env::temp_dir().join(format!(
            "shellx-cut-source-reveal-opener-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("registered.mp4");
        fs::write(&source, b"fixture").unwrap();
        #[cfg(target_os = "macos")]
        let opener_name = "open";
        #[cfg(not(target_os = "macos"))]
        let opener_name = "xdg-open";
        let opener = dir.join(opener_name);
        fs::write(&opener, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&opener, fs::Permissions::from_mode(0o700)).unwrap();
        let result = crate::spawn_gate::output(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "source_reveal::tests::file_manager_start_only_reports_launch_requested",
                ])
                .env(FIXTURE, &dir)
                .env("PATH", &dir),
        )
        .unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[cfg(unix)]
    #[test]
    fn file_manager_launch_failure_refuses_with_next_action() {
        const FIXTURE: &str = "CUT_SOURCE_REVEAL_MISSING_OPENER_FIXTURE";
        if let Some(dir) = std::env::var_os(FIXTURE) {
            let dir = PathBuf::from(dir);
            let source = dir.join("registered.mp4");
            let project = serde_json::json!({
                "assets": {
                    "asset-registered": { "path": source },
                }
            });
            let reply = reveal_registered_source(&project, "asset-registered");
            assert_eq!(reply, SourceRevealReply::refused(REVEAL_REFUSED));
            return;
        }

        let dir = std::env::temp_dir().join(format!(
            "shellx-cut-source-reveal-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("registered.mp4");
        fs::write(&source, b"fixture").unwrap();
        let result = crate::spawn_gate::output(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "source_reveal::tests::file_manager_launch_failure_refuses_with_next_action",
                ])
                .env(FIXTURE, &dir)
                .env("PATH", &dir),
        )
        .unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[test]
    fn launch_failure_refusal_keeps_a_next_action() {
        #[cfg(target_os = "linux")]
        assert!(REVEAL_REFUSED.contains("xdg-open") && REVEAL_REFUSED.contains("xdg-utils"));
        #[cfg(windows)]
        assert!(REVEAL_REFUSED.contains("File Explorer"));
        #[cfg(target_os = "macos")]
        assert!(REVEAL_REFUSED.contains("Finder"));
    }
}
