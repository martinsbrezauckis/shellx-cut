//! The no-replace producer boundary; existing media shape cannot mint origin.
use std::path::Path;

use crate::{CaptureManifest, ManifestError};

pub(super) fn require_existing(
    root: &Path,
    manifest: &CaptureManifest,
    output: &Path,
) -> Result<(), ManifestError> {
    if (manifest.has_pauses() || crate::paused_source_origin_recorded(output))
        && !crate::source_origin_matches(root, manifest, output)?
    {
        return Err(ManifestError::Invalid(
            "existing paused source has no matching producer origin; keep the original capture folder".into(),
        ));
    }
    Ok(())
}

pub(super) fn publish(
    root: &Path,
    part: &Path,
    output: &Path,
    manifest: &CaptureManifest,
    notes: &[String],
) -> Result<(), ManifestError> {
    if !notes.is_empty() {
        let name = output
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| ManifestError::Invalid("unsafe stitched output name".into()))?;
        super::notes::record(root, part, name, notes)?;
    }
    crate::publish_verified_source(part, output, manifest)?;
    if !notes.is_empty() {
        super::notes::remember_notes(output);
    }
    Ok(())
}
