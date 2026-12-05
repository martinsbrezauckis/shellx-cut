//! Carry verified raw producer origin across fresh Linux normalization.
use std::path::Path;

use record_recovery::{CaptureManifest, MANIFEST_FILE};

pub(crate) fn prepare(root: &Path, raw: &Path) -> Result<Option<CaptureManifest>, String> {
    let paused_origin = record_recovery::paused_source_origin_recorded(raw);
    if !record_recovery::is_plain_regular_file(&root.join(MANIFEST_FILE))
        .map_err(|error| format!("read raw source origin: {error}"))?
    {
        return if paused_origin {
            Err("paused raw source is missing its capture facts; keep the capture folder".into())
        } else {
            Ok(None)
        };
    }
    let manifest = record_recovery::read_manifest(root)
        .map_err(|error| format!("read raw source origin: {error}"))?;
    if (manifest.has_pauses() || paused_origin)
        && !record_recovery::source_origin_matches(root, &manifest, raw)
            .map_err(|error| format!("check raw source origin: {error}"))?
    {
        return Err(
            "paused raw source has no matching producer origin; keep the capture folder".into(),
        );
    }
    Ok(Some(manifest))
}

pub(crate) fn publish(
    staged: &Path,
    output: &Path,
    raw: &Path,
    manifest: Option<&CaptureManifest>,
) -> Result<(), String> {
    if let Some(manifest) = manifest {
        let root = output
            .parent()
            .ok_or("normalized source has no capture folder")?;
        let current =
            prepare(root, raw)?.ok_or("capture origin disappeared during normalization")?;
        if record_recovery::paused_source_binding(root, manifest)
            .map_err(|error| error.to_string())?
            != record_recovery::paused_source_binding(root, &current)
                .map_err(|error| error.to_string())?
        {
            return Err(
                "capture facts changed during normalization; keep the capture folder".into(),
            );
        }
        record_recovery::publish_verified_source(staged, output, manifest)
            .map_err(|error| format!("publish normalized source origin: {error}"))
    } else {
        record_recovery::publish_new_synced(staged, output)
            .map_err(|error| format!("publish normalized source: {error}"))
    }
}
