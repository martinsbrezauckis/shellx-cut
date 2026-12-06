//! Repair of a journal that ends in a torn, unsynced tail.
use std::fs;
use std::path::Path;

use super::Entry;
use crate::contract::{CaptureManifest, ManifestError, RecoveryReceipt};
use crate::manifest::{io, is_plain_dir, is_plain_regular_file, MANIFEST_FILE};

/// Quarantine exactly the unsynced final bytes then replace the journal with its
/// synced prefix plus a single sealed receipt. The journal receipt is authoritative;
/// no independent receipt file can disagree after a crash.
pub(crate) fn repair_torn(
    root: &Path,
    manifest: &CaptureManifest,
    receipt: &RecoveryReceipt,
) -> Result<std::path::PathBuf, ManifestError> {
    let manifest_path = root.join(MANIFEST_FILE);
    crate::writer_fence::ensure_free(&manifest_path)?;
    #[cfg(test)]
    crate::writer_fence::hooks::before_replace();
    if !is_plain_dir(root)? || !is_plain_regular_file(&manifest_path)? {
        return Err(ManifestError::Invalid(
            "manifest root or file is not a local regular path".into(),
        ));
    }
    // The write lock of this recording folder, taken with the fence checked
    // again inside it and the journal at the path verified to be the file the
    // handle identifies; held through the quarantine write, the rename and its
    // sync, so a take-back registered meanwhile waits for the whole
    // replacement and then finds a journal that is not its own. The handle is
    // only used to identify the file and is closed before the rename (Windows).
    let _section = {
        let handle = crate::single_name::open_regular_nofollow(&manifest_path)
            .map_err(|source| io(&manifest_path, source))?;
        crate::writer_fence::WriteSection::enter(root, &handle)?
    };
    let tail = manifest
        .torn_tail_bytes
        .as_deref()
        .ok_or_else(|| ManifestError::Invalid("manifest has no torn tail to repair".into()))?;
    let quarantine = root.join("quarantine");
    fs::create_dir_all(&quarantine).map_err(|source| io(&quarantine, source))?;
    if !is_plain_dir(&quarantine)? {
        return Err(ManifestError::Invalid("unsafe quarantine directory".into()));
    }
    let tail_path = quarantine.join("capture.manifest.torn-tail.jsonl");
    crate::atomic::replace_synced(&tail_path, tail).map_err(|source| io(&tail_path, source))?;
    let mut repaired = manifest.valid_prefix.clone();
    repaired.extend(serde_json::to_vec(&Entry::Receipt(receipt.clone()))?);
    repaired.push(b'\n');
    #[cfg(test)]
    crate::writer_fence::hooks::in_replace();
    crate::atomic::replace_synced(&manifest_path, &repaired)
        .map_err(|source| io(&manifest_path, source))?;
    Ok(tail_path)
}
