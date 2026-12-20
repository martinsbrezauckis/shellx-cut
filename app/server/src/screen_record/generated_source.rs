//! Admission for a take that Cut itself saved in the active project's capture
//! cache. The exception is for one exact capture file, never for a project or
//! private-home directory.

use std::fs;
use std::path::Path;

use cut_core::{error_codes, CutError};
use record_recovery::{read_manifest, RecoveryState};

use super::recovery::validate_capture_id;

fn plain(path: &Path, directory: bool) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| {
        !meta.file_type().is_symlink()
            && !cut_core::reparse::names_another_entry(&meta)
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            }
    })
}

/// A checked project asset may read its exact own capture file under an
/// isolated Cut home. The ordinary source verifier still compares the saved
/// asset hash against the current bytes before returning it to a caller.
pub(crate) fn is_project_take(project_dir: &Path, source: &Path, canonical: &Path) -> bool {
    let Ok(project) = project_dir.canonicalize() else {
        return false;
    };
    let cache = project.join("cache");
    let recordings = cache.join("screen_record");
    let Some(capture) = canonical.parent() else {
        return false;
    };
    let Some(id) = capture.file_name().and_then(|id| id.to_str()) else {
        return false;
    };
    if capture.parent() != Some(recordings.as_path())
        || validate_capture_id(id).is_err()
        || !plain(&cache, true)
        || !plain(&recordings, true)
        || !plain(capture, true)
        || !plain(source, false)
        || !plain(canonical, false)
        || !plain(&capture.join("recovered-to-timeline.json"), false)
    {
        return false;
    }
    let Ok(manifest) = read_manifest(capture) else {
        return false;
    };
    if manifest.start.capture_id != id || manifest.has_torn_tail() {
        return false;
    }
    let Some(receipt) = manifest.receipt else {
        return false;
    };
    let name = canonical.file_name().and_then(|name| name.to_str());
    matches!(
        (receipt.state, receipt.source.as_deref(), name),
        (
            RecoveryState::Complete,
            Some("source.mp4"),
            Some("source.mp4")
        ) | (
            RecoveryState::Recovered,
            Some("recovered.mp4"),
            Some("recovered.mp4")
        ) | (
            RecoveryState::Complete | RecoveryState::Recovered,
            Some("source.mp4" | "recovered.mp4"),
            Some("recovered-take.mp4"),
        )
    )
}

/// A project file and its journal can be edited. Producer origin is stored
/// outside the project when Cut publishes the capture output, so a received
/// project or a planted file at the expected name cannot authorize itself.
pub(crate) fn producer_origin_matches(canonical: &Path) -> bool {
    let Some(capture) = canonical.parent() else {
        return false;
    };
    let Ok(manifest) = read_manifest(capture) else {
        return false;
    };
    match canonical.file_name().and_then(|name| name.to_str()) {
        Some("source.mp4" | "recovered.mp4") => {
            record_recovery::source_origin_matches(capture, &manifest, canonical).unwrap_or(false)
        }
        Some("recovered-take.mp4") => {
            cut_media::cache_trust::trusted_bound(canonical, &joined_take_binding(capture))
        }
        _ => false,
    }
}

pub(crate) fn joined_take_binding(capture: &Path) -> String {
    let canonical = capture
        .canonicalize()
        .unwrap_or_else(|_| capture.to_path_buf());
    format!("screen_record.recover\n{}", canonical.display())
}

/// Publish only freshly muxed bytes and retain origin outside the project.
/// Never derive an origin from an existing destination or editable journal.
pub(crate) fn publish_joined_take(
    staged: &Path,
    joined: &Path,
    capture: &Path,
) -> Result<(), CutError> {
    let staged_hash = crate::project_copy_source::full_file_digest(staged)?;
    super::recovery::private_output::publish(staged, joined).map_err(|refused| {
        let cause = if refused.0.ends_with("it was left untouched") {
            "The existing recovered take was left untouched."
        } else {
            "The recovered recording could not be saved."
        };
        CutError::new(
            error_codes::CONFLICT,
            "recovery refused: the recovered take could not be saved by its name",
            cause,
        )
        .with_suggested_action(
            "Move the existing recovered-take.mp4 to a safe location outside the recording folder, then recover again.",
        )
    })?;
    if !cut_media::cache_trust::remember_bound_hash(
        joined,
        &joined_take_binding(capture),
        &staged_hash,
    ) {
        return Err(CutError::new(
            error_codes::IO,
            "recovered recording origin could not be retained",
            "The recovered recording was saved, but Cut could not verify its origin.",
        )
        .with_suggested_action("Keep the recording folder and any saved take. Check access to Cut's data folder, then try Recover recordings again."));
    }
    Ok(())
}
