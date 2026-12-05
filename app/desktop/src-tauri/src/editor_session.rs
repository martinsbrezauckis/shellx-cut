//! Private editor credential for the one engine owned by this shell.
//! The launch pipe supplies a random root; this role gets a distinct value.

use super::{EngineProcess, EngineState, EngineStatus};
use sha2::{Digest, Sha256};
use std::sync::Mutex;

/// A root belongs to exactly one child and one selected document.
pub(crate) struct OwnedEngineIdentity {
    pub(crate) root: String,
    pub(crate) page: tauri::Url,
    pub(crate) child_id: u32,
}
pub(crate) struct DesktopRelayIdentity(pub(crate) Mutex<Option<OwnedEngineIdentity>>);

pub(crate) fn owned_main_identity(
    window: &tauri::WebviewWindow,
    identity: &DesktopRelayIdentity,
    engine: &EngineStatus,
    process: &EngineProcess,
) -> Result<Option<String>, String> {
    if window.label() != "main" {
        return Err("The editor window is not authorized.".into());
    }
    // Keep this lock through the liveness check and clone. A restart cannot
    // pair an old document with the next child's root.
    let record = identity
        .0
        .lock()
        .map_err(|_| "The editor connection is unavailable.")?;
    let status = engine
        .0
        .lock()
        .map_err(|_| "The editor connection is unavailable.")?;
    let url = match &*status {
        EngineState::Wired {
            url,
            mode: "spawned",
            ui: true,
            ..
        } => url,
        EngineState::Wired {
            mode: "external", ..
        } => return Ok(None),
        _ => return Err("The editor connection is unavailable.".into()),
    };
    let record = record
        .as_ref()
        .ok_or("The editor connection is unavailable.")?;
    let expected: tauri::Url = url.parse().map_err(|_| "The editor address is invalid.")?;
    if record.page.origin() != expected.origin() || window.url().ok().as_ref() != Some(&record.page)
    {
        return Err("The editor page is not authorized.".into());
    }
    let mut slot = process
        .0
        .lock()
        .map_err(|_| "The editor connection is unavailable.")?;
    let child = slot
        .as_mut()
        .ok_or("The editor connection is unavailable.")?;
    if child.id() != record.child_id || !matches!(child.try_wait(), Ok(None)) {
        return Err("The editor engine is no longer running.".into());
    }
    Ok(Some(record.root.clone()))
}

const DOMAIN: &[u8] = b"shellx-cut/editor-session/v1\0";

pub(crate) fn derive(launch_identity: &str) -> Option<String> {
    if launch_identity.len() != 64 || !launch_identity.is_ascii() {
        return None;
    }
    let mut root = [0u8; 32];
    for (index, byte) in root.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&launch_identity[index * 2..index * 2 + 2], 16).ok()?;
    }
    let mut digest = Sha256::new();
    digest.update(DOMAIN);
    digest.update(root);
    Some(
        digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// Only the selected main webview of the owned engine may receive this role.
#[tauri::command]
pub(crate) fn editor_session(
    window: tauri::WebviewWindow,
    identity: tauri::State<'_, DesktopRelayIdentity>,
    engine: tauri::State<'_, super::EngineStatus>,
    process: tauri::State<'_, super::EngineProcess>,
) -> Result<Option<String>, String> {
    owned_main_identity(&window, &identity, &engine, &process)?
        .map(|root| derive(&root).ok_or_else(|| "The editor connection is invalid.".into()))
        .transpose()
}
