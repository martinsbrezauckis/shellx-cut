//! Validation for the single server-owned rehearsal playback file.

use cut_core::{error_codes, CutError};
use std::path::{Component, Path, PathBuf};

/// Validate recorder output against the owned root. The only accepted result is
/// the native backend's fixed regular `source.mp4`; neither user input nor a
/// recorder-returned arbitrary output name can become a playback target.
pub(crate) fn media_relative_in_root(root: &Path, reported: &Path) -> Result<PathBuf, CutError> {
    let canonical_root = root.canonicalize().map_err(|_| {
        CutError::new(
            error_codes::IO,
            "the disposable rehearsal workspace is unavailable",
            "The rehearsal folder could not be accessed.",
        )
        .with_suggested_action("Check access to the temporary folder, then record a new rehearsal.")
    })?;
    if !reported.is_absolute() {
        return Err(CutError::new(
            error_codes::IO,
            "the rehearsal could not be played",
            "the recorded video was returned with a relative path",
        )
        .with_suggested_action(
            "Record a new rehearsal; if this happens again, report this message to support.",
        ));
    }
    let metadata = std::fs::symlink_metadata(reported).map_err(|_| {
        CutError::new(
            error_codes::IO,
            "the native rehearsal did not produce playable media",
            "The rehearsal folder could not be accessed.",
        )
        .with_suggested_action(
            "Check free space and access to the temporary folder, then record a new rehearsal.",
        )
    })?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() || metadata.len() == 0 {
        return Err(CutError::new(
            error_codes::IO,
            "the native rehearsal did not produce playable media",
            "the recorded video was empty or was not a regular file",
        )
        .with_suggested_action(
            "Record a new rehearsal; if this happens again, report this message to support.",
        ));
    }
    let canonical_media = reported.canonicalize().map_err(|_| {
        CutError::new(
            error_codes::IO,
            "the native rehearsal media could not be verified",
            "The rehearsal folder could not be accessed.",
        )
        .with_suggested_action("Check access to the temporary folder, then record a new rehearsal.")
    })?;
    let relative = canonical_media.strip_prefix(&canonical_root).map_err(|_| {
        CutError::new(
            error_codes::IO,
            "the rehearsal video could not be used",
            "the recorded video is outside the rehearsal folder",
        )
        .with_suggested_action(
            "Record a new rehearsal; if this happens again, report this message to support.",
        )
    })?;
    if relative != Path::new("source.mp4")
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(CutError::new(
            error_codes::IO,
            "the rehearsal video could not be used",
            "the recorded video is not the expected source.mp4 file in the rehearsal folder",
        )
        .with_suggested_action(
            "Record a new rehearsal; if this happens again, report this message to support.",
        ));
    }
    Ok(relative.to_path_buf())
}
