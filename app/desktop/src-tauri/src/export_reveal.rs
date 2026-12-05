//! Open an export folder using only current engine-owned output identities.
//! The renderer supplies no filesystem path. The shell reads either the
//! current default destination or a named render receipt from cutd, validates
//! the path text before any filesystem call, rejects symlinks/junctions, and
//! fences the resolved location to the engine's authorized export roots.

use serde::Serialize;
use serde_json::Value;
#[cfg(any(windows, target_os = "macos"))]
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ExportRevealReply {
    LaunchRequested { message: String },
    Refused { message: String },
}

impl ExportRevealReply {
    pub fn refused(message: impl Into<String>) -> Self {
        Self::Refused {
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevealTarget {
    Folder(PathBuf),
    File(PathBuf),
}

#[cfg(target_os = "macos")]
const MACOS_BUNDLE_EXTENSIONS: &[&str] = &[
    "app",
    "bundle",
    "framework",
    "plugin",
    "kext",
    "prefpane",
    "appex",
    "xpc",
];

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

fn non_local_refusal() -> ExportRevealReply {
    ExportRevealReply::refused(
        "The export folder is not a local folder. Choose a local export folder or export again, then try again.",
    )
}

fn outside_fence_refusal() -> ExportRevealReply {
    ExportRevealReply::refused(
        "The export location is outside the open project's authorized export folders, so Cut did not open it.",
    )
}

fn symlink_refusal() -> ExportRevealReply {
    ExportRevealReply::refused(
        "The export location is a link rather than a regular local folder, so Cut did not open it.",
    )
}

fn missing_folder_refusal() -> ExportRevealReply {
    ExportRevealReply::refused(
        "The export folder is not available. Export a file or choose another folder, then try again",
    )
}

#[cfg(target_os = "macos")]
fn bundle_refusal() -> ExportRevealReply {
    ExportRevealReply::refused(
        "Cut cannot open an application or bundle folder as an export destination. Choose a regular folder in Settings, then try again.",
    )
}

/// Pure, host-independent validation of path text BEFORE any filesystem call.
/// Refuses Windows UNC/network paths, device/NT namespaces, verbatim non-drive
/// forms, URI schemes, NUL bytes, traversal (`..`), and reserved device names.
/// Normalizes a canonical Windows local-drive verbatim prefix (`\\?\C:\...`)
/// to `C:\...` so engine-canonicalized paths work on Windows without passing
/// `\\?\` to Explorer.
pub fn validate_local_path_text(raw: &str) -> Result<String, ExportRevealReply> {
    if raw.trim().is_empty() || raw.contains('\0') || raw.contains("://") {
        return Err(non_local_refusal());
    }
    let bytes = raw.as_bytes();
    let starts_two_seps =
        bytes.len() >= 2 && matches!(bytes[0], b'\\' | b'/') && matches!(bytes[1], b'\\' | b'/');

    let normalized = if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let rb = rest.as_bytes();
        if rb.len() >= 3 && rb[0].is_ascii_alphabetic() && rb[1] == b':' && rb[2] == b'\\' {
            rest
        } else {
            return Err(non_local_refusal());
        }
    } else if starts_two_seps
        || raw.starts_with(r"\??\")
        || raw.starts_with("/??/")
        || raw.starts_with(r"\\.\")
        || raw.starts_with("//./")
    {
        return Err(non_local_refusal());
    } else {
        raw
    };

    let nb = normalized.as_bytes();
    let is_posix_abs = normalized.starts_with('/');
    let rest_after_root = if is_posix_abs {
        &normalized[1..]
    } else if nb.len() >= 3
        && nb[0].is_ascii_alphabetic()
        && nb[1] == b':'
        && matches!(nb[2], b'\\' | b'/')
    {
        &normalized[3..]
    } else {
        return Err(non_local_refusal());
    };

    for segment in rest_after_root.split(['/', '\\']) {
        if segment == ".." || segment.contains(':') {
            return Err(non_local_refusal());
        }
        let stem = segment
            .trim_end_matches([' ', '.'])
            .split('.')
            .next()
            .unwrap_or("");
        if !stem.is_empty() && WINDOWS_RESERVED_NAMES.contains(&stem.to_ascii_lowercase().as_str())
        {
            return Err(non_local_refusal());
        }
    }

    Ok(normalized.to_string())
}

/// Pure, host-independent check for macOS bundle-like directory names.
#[cfg(target_os = "macos")]
pub fn is_bundle_like_name(name: &str) -> bool {
    let trimmed = name.trim_end_matches(['/', '\\']);
    let Some(leaf) = trimmed.rsplit(['/', '\\']).next() else {
        return false;
    };
    let leaf = leaf.trim_end_matches('.');
    let Some((_, ext)) = leaf.rsplit_once('.') else {
        return false;
    };
    MACOS_BUNDLE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
}

/// Pure + metadata-safe check for macOS bundles (bundle suffix or `Contents/Info.plist`).
#[cfg(target_os = "macos")]
pub fn is_bundle_like_dir(path: &Path) -> bool {
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(is_bundle_like_name)
    {
        return true;
    }
    let contents = path.join("Contents");
    std::fs::symlink_metadata(&contents)
        .is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
        && std::fs::symlink_metadata(contents.join("Info.plist")).is_ok()
}

pub(crate) fn reveal_export_folder_blocking(
    url: String,
    render_id: Option<String>,
    endpoint: Option<&crate::close_guard::OwnedEngineEndpoint>,
) -> ExportRevealReply {
    let Ok(origin) = crate::validated_engine_origin(&url) else {
        return ExportRevealReply::refused(
            "Cut is not connected. Reopen Cut, then try Open folder again.",
        );
    };
    let addr = origin.trim_start_matches("http://");
    let status = match post_verb_result(
        addr,
        "project.get_output_dir",
        "{}",
        "Open a project to see its export folder",
        endpoint,
    ) {
        Ok(value) => value,
        Err(reply) => return reply,
    };

    let target = match render_id.as_deref() {
        Some(id) => {
            let receipt = match post_verb_result(
                addr,
                "verify.checks",
                &serde_json::json!({"render_id": id}).to_string(),
                "This export is not available in the open project",
                endpoint,
            ) {
                Ok(value) => value,
                Err(reply) => return reply,
            };
            let roots = match parse_authorized_roots(&status) {
                Ok(roots) => roots,
                Err(reply) => return reply,
            };
            file_from_receipt(&receipt, id, &roots).map(RevealTarget::File)
        }
        None => folder_from_status(&status).map(RevealTarget::Folder),
    };

    match target {
        Ok(target) => open_target(&target),
        Err(reply) => reply,
    }
}

fn post_verb_result(
    addr: &str,
    verb: &str,
    args: &str,
    missing_result_msg: &str,
    endpoint: Option<&crate::close_guard::OwnedEngineEndpoint>,
) -> Result<Value, ExportRevealReply> {
    let raw = crate::http_post_json(addr, &format!("/api/verb/{verb}"), args, endpoint).map_err(
        |_| {
            ExportRevealReply::refused(
                "Cut could not find the export folder. Check the connection and try again.",
            )
        },
    )?;
    let envelope: Value = serde_json::from_str(&raw).map_err(|_| {
        ExportRevealReply::refused(
            "Cut could not read the export folder. Try opening the project again.",
        )
    })?;
    envelope
        .get("result")
        .cloned()
        .ok_or_else(|| ExportRevealReply::refused(missing_result_msg))
}

pub fn parse_authorized_roots(status: &Value) -> Result<Vec<PathBuf>, ExportRevealReply> {
    let Some(items) = status.get("authorized_roots").and_then(Value::as_array) else {
        return Err(outside_fence_refusal());
    };
    let mut roots = Vec::new();
    for item in items {
        let Some(raw) = item.as_str() else {
            return Err(non_local_refusal());
        };
        let norm = validate_local_path_text(raw)?;
        let path = PathBuf::from(&norm);
        if !path.is_absolute() {
            return Err(non_local_refusal());
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            continue;
        }
        if let Ok(canon) = path.canonicalize() {
            if canon.is_dir() && !roots.contains(&canon) {
                roots.push(canon);
            }
        }
    }
    if roots.is_empty() {
        return Ok(roots);
    }
    Ok(roots)
}

pub fn folder_from_status(status: &Value) -> Result<PathBuf, ExportRevealReply> {
    let raw = status
        .get("resolved_dir")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ExportRevealReply::refused("Open a project to see its export folder"))?;
    let norm = validate_local_path_text(raw)?;
    let folder = PathBuf::from(&norm);
    if !folder.is_absolute() {
        return Err(non_local_refusal());
    }
    let meta = std::fs::symlink_metadata(&folder).map_err(|_| missing_folder_refusal())?;
    if meta.file_type().is_symlink() {
        return Err(symlink_refusal());
    }
    if !meta.file_type().is_dir() {
        return Err(missing_folder_refusal());
    }
    let roots = parse_authorized_roots(status)?;
    verify_plain_dir_in_roots(&folder, &roots, true)?;
    Ok(folder)
}

pub fn file_from_receipt(
    receipt: &Value,
    render_id: &str,
    authorized_roots: &[PathBuf],
) -> Result<PathBuf, ExportRevealReply> {
    if render_id.is_empty() || receipt.get("render_id").and_then(Value::as_str) != Some(render_id) {
        return Err(ExportRevealReply::refused(
            "This render is no longer available in the open project",
        ));
    }
    let raw = receipt
        .get("output_path")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ExportRevealReply::refused("This render has no saved video to show"))?;
    let norm = validate_local_path_text(raw)?;
    let file_path = PathBuf::from(&norm);
    if !file_path.is_absolute() {
        return Err(non_local_refusal());
    }
    let file_meta = std::fs::symlink_metadata(&file_path).map_err(|_| {
        ExportRevealReply::refused("The rendered video is no longer at its saved location")
    })?;
    if file_meta.file_type().is_symlink() {
        return Err(symlink_refusal());
    }
    if !file_meta.file_type().is_file() {
        return Err(ExportRevealReply::refused(
            "The rendered video is no longer at its saved location",
        ));
    }
    let parent = file_path.parent().ok_or_else(non_local_refusal)?;
    let matched_root = verify_plain_dir_in_roots(parent, authorized_roots, false)?;
    let canon_file = file_path.canonicalize().map_err(|_| {
        ExportRevealReply::refused("The rendered video is no longer at its saved location")
    })?;
    if !canon_file.starts_with(&matched_root) {
        return Err(outside_fence_refusal());
    }
    let canon_meta = std::fs::symlink_metadata(&canon_file).map_err(|_| {
        ExportRevealReply::refused("The rendered video is no longer at its saved location")
    })?;
    if canon_meta.file_type().is_symlink() || !canon_meta.file_type().is_file() {
        return Err(symlink_refusal());
    }
    Ok(file_path)
}

fn verify_plain_dir_in_roots(
    dir: &Path,
    authorized_roots: &[PathBuf],
    exact_root: bool,
) -> Result<PathBuf, ExportRevealReply> {
    if authorized_roots.is_empty() {
        return Err(outside_fence_refusal());
    }
    let meta = std::fs::symlink_metadata(dir).map_err(|_| missing_folder_refusal())?;
    if meta.file_type().is_symlink() {
        return Err(symlink_refusal());
    }
    if !meta.file_type().is_dir() {
        return Err(missing_folder_refusal());
    }
    let canon_dir = dir.canonicalize().map_err(|_| missing_folder_refusal())?;
    if !canon_dir.is_dir() {
        return Err(missing_folder_refusal());
    }
    let matched_root = authorized_roots
        .iter()
        .find(|root| {
            if exact_root {
                *root == &canon_dir
            } else {
                canon_dir.starts_with(root)
            }
        })
        .cloned()
        .ok_or_else(outside_fence_refusal)?;

    // Reject any symlink/junction component from the matched root down to `dir`
    // without touching system-wide ancestor links such as macOS /var -> /private/var.
    let mut current = dir;
    loop {
        let anc_meta = std::fs::symlink_metadata(current).map_err(|_| missing_folder_refusal())?;
        if anc_meta.file_type().is_symlink() || !anc_meta.file_type().is_dir() {
            return Err(symlink_refusal());
        }
        #[cfg(target_os = "macos")]
        if is_bundle_like_dir(current) {
            return Err(bundle_refusal());
        }
        let canon_anc = current
            .canonicalize()
            .map_err(|_| missing_folder_refusal())?;
        if canon_anc == matched_root {
            break;
        }
        if !canon_anc.starts_with(&matched_root) {
            return Err(outside_fence_refusal());
        }
        current = current.parent().ok_or_else(outside_fence_refusal)?;
    }

    #[cfg(target_os = "macos")]
    if is_bundle_like_dir(&canon_dir) {
        return Err(bundle_refusal());
    }

    Ok(matched_root)
}

pub fn open_target(target: &RevealTarget) -> ExportRevealReply {
    let mut command = reveal_command(target);
    // Explorer can exit with code 1 on success. Report only process creation
    // consistently across platforms.
    match crate::spawn_gate::spawn(&mut command) {
        Ok(_) => ExportRevealReply::LaunchRequested {
            message: "File manager launch requested.".into(),
        },
        Err(_) => ExportRevealReply::refused(
            "The file manager could not open the export folder. Open the path shown in Settings instead",
        ),
    }
}

pub fn reveal_command(target: &RevealTarget) -> Command {
    #[cfg(windows)]
    {
        let mut command = Command::new("explorer.exe");
        command.args(windows_reveal_args(target));
        command
    }
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("open");
        command.args(macos_reveal_args(target));
        command
    }
    #[cfg(target_os = "linux")]
    {
        let mut command = Command::new("xdg-open");
        let dir = match target {
            RevealTarget::Folder(dir) => dir.as_path(),
            RevealTarget::File(file) => file.parent().unwrap_or(file.as_path()),
        };
        command.arg(dir);
        command
    }
}

#[cfg(windows)]
pub fn windows_reveal_args(target: &RevealTarget) -> Vec<OsString> {
    match target {
        RevealTarget::Folder(dir) => vec![dir.as_os_str().to_owned()],
        RevealTarget::File(file) => vec![OsString::from("/select,"), file.as_os_str().to_owned()],
    }
}

#[cfg(target_os = "macos")]
pub fn macos_reveal_args(target: &RevealTarget) -> Vec<OsString> {
    match target {
        RevealTarget::Folder(dir) => vec![dir.as_os_str().to_owned()],
        RevealTarget::File(file) => vec![OsString::from("-R"), file.as_os_str().to_owned()],
    }
}
