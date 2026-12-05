//! Producer origin of a capture source, bound to immutable capture evidence.
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::{CaptureManifest, ManifestError};

/// Shared domain for a freshly stitched/normalized source and its readers.
/// Terminal receipts are excluded: sealing a successful Stop must not change
/// what its source was made from. Full checkpoint SHA/media/facts are included.
pub fn paused_source_binding(
    root: &Path,
    manifest: &CaptureManifest,
) -> Result<String, ManifestError> {
    let canonical =
        std::fs::canonicalize(root).map_err(|source| crate::manifest::io(root, source))?;
    let facts = serde_json::to_vec(&(
        &manifest.start,
        &manifest.checkpoints,
        manifest.pause_spans().spans(),
        manifest.open_pause_start_ms(),
    ))?;
    let mut hash = Sha256::new();
    hash.update(b"shellx-cut/paused-source/1\0");
    hash.update((canonical.as_os_str().as_encoded_bytes().len() as u64).to_le_bytes());
    hash.update(canonical.as_os_str().as_encoded_bytes());
    hash.update(facts);
    if !manifest.settings_cuts().is_empty() {
        hash.update(b"shellx-cut/settings-cut/1\0");
        hash.update(serde_json::to_vec(manifest.settings_cuts())?);
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// Whether this fixed source name carries a previously paused producer's
/// external proof requirement, independently of current bytes or manifest.
/// This is not approval; readers must still check the immutable binding.
pub fn paused_source_origin_recorded(output: &Path) -> bool {
    cut_media::cache_trust::paused_source_origin_recorded(output)
}

/// Read-only origin check; it neither probes media nor creates a trust record.
pub fn source_origin_matches(
    root: &Path,
    manifest: &CaptureManifest,
    output: &Path,
) -> Result<bool, ManifestError> {
    if !crate::is_plain_dir(root)? || !crate::is_plain_regular_file(output)? {
        return Ok(false);
    }
    Ok(cut_media::cache_trust::trusted_bound(
        output,
        &paused_source_binding(root, manifest)?,
    ))
}

/// Match producer-recorded metadata for display only. Media admission still
/// uses source_origin_matches to verify the current source bytes.
pub fn source_origin_stat_matches(
    root: &Path,
    manifest: &CaptureManifest,
    output: &Path,
) -> Result<bool, ManifestError> {
    if !crate::is_plain_dir(root)? || !crate::is_plain_regular_file(output)? {
        return Ok(false);
    }
    Ok(cut_media::cache_trust::paused_source_stat_matches(
        output,
        &paused_source_binding(root, manifest)?,
    ))
}

/// Publish freshly verified producer bytes without replacing an existing name,
/// then retain their staged digest and immutable capture binding outside the
/// capture folder. Only producers call this; readers use source_origin_matches.
pub fn publish_verified_source(
    staged: &Path,
    output: &Path,
    manifest: &CaptureManifest,
) -> Result<(), ManifestError> {
    let root = output
        .parent()
        .ok_or_else(|| ManifestError::Invalid("published source has no capture folder".into()))?;
    let binding = paused_source_binding(root, manifest)?;
    // These are still private staged bytes, never bytes read from an existing
    // destination after publication. A substituted output cannot gain origin.
    let hash = crate::manifest::sha256(staged)?;
    let paused = manifest.has_pauses();
    let staged_metadata = paused.then(|| std::fs::metadata(staged).ok()).flatten();
    crate::atomic::publish_new_synced(staged, output)
        .map_err(|source| crate::manifest::io(output, source))?;
    let remembered = if paused {
        cut_media::cache_trust::remember_paused_source_hash(
            output,
            &binding,
            &hash,
            staged_metadata.as_ref(),
        )
    } else {
        cut_media::cache_trust::remember_bound_hash(output, &binding, &hash)
    };
    if !remembered {
        return Err(ManifestError::Invalid(
            "source was saved but its producer origin could not be retained; keep the capture folder".into(),
        ));
    }
    Ok(())
}
