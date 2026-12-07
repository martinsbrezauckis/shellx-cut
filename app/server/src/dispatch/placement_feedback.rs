//! Keep placement errors readable on every client, including controlled retries.

use cut_core::VerbResult;

fn handles(verb: &str) -> bool {
    matches!(
        verb,
        "edit.insert_linked" | "edit.insert" | "edit.overwrite" | "edit.add_track"
    )
}

/// Project admission, replay, and finalization feedback before sending it.
pub(super) fn redact_result(name: &str, result: &mut VerbResult) {
    if !handles(name) {
        return;
    }
    if let Some(error) = &mut result.error {
        if let Some(io) = error.io_diagnostic.take() {
            error.marker = None;
            if let Some(op_id) = &io.journal_op_id {
                tracing::warn!(op_id = %op_id, kind = ?io.kind, native_code = ?io.native_code, "Could not save timeline edit");
                error.message = "The timeline edit could not be saved.".into();
                error.cause = "Cut could not write to the project history.".into();
            } else {
                error.message = "The timeline edit could not be started.".into();
                error.cause = "Cut could not read the project history.".into();
            }
            error.suggested_action = Some(
                "Check that the project folder and its files are writable and that the drive has free space. Reopen the project and try the edit again.".into(),
            );
        }
    }
    redact_warnings(name, result);
}

/// Remove private warning detail before finalization can persist the reply.
pub(super) fn redact_warnings(name: &str, result: &mut VerbResult) {
    if !handles(name) {
        return;
    }
    for warning in result.warnings.iter_mut().flatten() {
        if matches!(
            warning.code.as_str(),
            "journal_identity_refresh_degraded"
                | "project_cache_write_failed"
                | "request_receipt_write_failed"
        ) {
            warning.detail.remove("cause");
        }
    }
}
