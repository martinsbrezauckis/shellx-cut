//! Shared refusal text for source verification.

use cut_core::{error_codes, CutError, ErrorMarker};

pub(super) fn unverified_record_error(recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "This media has no import record that can be checked",
        format!(
            "{recorded_path} has no import record that can be checked, so it cannot be used here"
        ),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Relink this file with media.relink {asset, path} or add it to the project again, then try again.",
    )
}

pub(super) fn missing_error(file_name: &str, recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        format!("{file_name} is missing and could not be checked"),
        format!("{recorded_path} is missing on disk, so it cannot be checked or used"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Restore access to this file or relink it with media.relink {asset, path}, then try again.",
    )
}

pub(super) fn changed_error(file_name: &str, recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "This media file changed since it was added to this project",
        format!("{file_name} ({recorded_path}) changed on disk since it was added to this project"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Relink this file with media.relink {asset, path} or choose Use the new file in Assets, then try again.",
    )
}

pub(super) fn changed_during_check_error(file_name: &str, recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        format!("{file_name} changed while it was being checked"),
        format!("{recorded_path} changed on disk while Cut was checking it"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Wait for the file to finish changing, then try again or relink it with media.relink {asset, path}.",
    )
}

pub(super) fn state_home_error(recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "Cut's private data cannot be used as project media",
        format!("{recorded_path} is in Cut's private data folder"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Choose the original media outside Cut's data folder, then add it to the project again.",
    )
}

pub(super) fn unreadable_error(file_name: &str, recorded_path: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        format!("{file_name} could not be checked"),
        format!("{recorded_path} is not a regular readable file and could not be checked"),
    )
    .with_marker(ErrorMarker::PathInText(recorded_path.into()))
    .with_suggested_action(
        "Restore access to a regular media file or relink it with media.relink {asset, path}, then try again.",
    )
}
