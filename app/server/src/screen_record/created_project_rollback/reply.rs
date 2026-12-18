//! Truthful, path-free replies for a refused or half-finished no-project Start.

use super::RollbackOutcome;
use cut_core::CutError;
use serde_json::json;

pub(crate) fn refused_fallback_reply(
    error: CutError,
    outcome: RollbackOutcome,
) -> cut_core::VerbResult {
    cut_core::VerbResult {
        ok: false,
        result: Some(outcome.as_reply_payload()),
        op_ids: None,
        warnings: None,
        project_revision: None,
        error: Some(path_free_error(&error)),
    }
}

/// Reply for a failure after the native capture already started: the take IS
/// running, so the reply carries its id and never claims the Start was refused.
pub(crate) fn running_take_failure_reply(
    error: CutError,
    capture_id: &str,
    duration_ms: Option<u64>,
) -> cut_core::VerbResult {
    tracing::warn!(failure_kind = "project_activation", capture_id = %capture_id);
    let mut payload = RollbackOutcome::Incomplete.as_reply_payload();
    payload["capture_id"] = json!(capture_id);
    payload["status"] = json!("recording");
    payload["take_running"] = json!(true);
    payload["duration_ms"] = json!(duration_ms);
    payload["open_ended"] = json!(duration_ms.is_none());
    cut_core::VerbResult {
        ok: false,
        result: Some(payload),
        op_ids: None,
        warnings: None,
        project_revision: None,
        error: Some(path_free_error(&error)),
    }
}

/// Keep the stable code and use a fixed public refusal. Native and I/O text
/// remains private regardless of whether it happens to contain a path.
pub(crate) fn path_free_error(error: &CutError) -> CutError {
    let (message, cause, action) = if error.code == cut_core::error_codes::IO
        && error.message == crate::projects_index::LOCK_BUSY_MESSAGE
    {
        (
            crate::projects_index::LOCK_BUSY_MESSAGE,
            crate::projects_index::LOCK_BUSY_MESSAGE,
            "Wait for the other ShellX Cut to finish saving your project list, then try again.",
        )
    } else if error
        .requirement
        .as_ref()
        .is_some_and(|requirement| requirement.id == "microphone_permission")
    {
        match error.cause.as_str() {
            "macos_denied" => (
                "microphone permission is needed to record voiceover",
                "macos_denied",
                "Turn on ShellX Cut in System Settings > Privacy & Security > Microphone, then press Record voiceover again",
            ),
            "macos_restricted" => (
                "microphone permission is needed to record voiceover",
                "macos_restricted",
                "Turn on ShellX Cut in System Settings > Privacy & Security > Microphone, then press Record voiceover again",
            ),
            _ => (
                "Recording did not start.",
                "The project could not be prepared for recording.",
                "Check the recording settings and try again.",
            ),
        }
    } else if error.code == cut_core::error_codes::CONFLICT
        && error.message == record_capture::WGC_REAPER_ACTIVE_MESSAGE
    {
        (
            record_capture::WGC_REAPER_ACTIVE_MESSAGE,
            record_capture::WGC_REAPER_ACTIVE_CAUSE,
            record_capture::WGC_REAPER_ACTIVE_ACTION,
        )
    } else {
        (
            "Recording did not start.",
            "The project could not be prepared for recording.",
            "Check the recording settings and try again.",
        )
    };
    CutError {
        code: error.code.clone(),
        message: message.into(),
        clip_id: error.clip_id.clone(),
        at_ms: error.at_ms,
        cause: cause.into(),
        suggested_action: Some(action.into()),
        requirement: error.requirement.clone(),
        io_diagnostic: None,
        marker: None,
    }
}

/// Why a fallback project could not be created.
#[derive(Debug)]
pub(crate) enum CreateFailure {
    /// Refused before any project folder existed.
    NoFolder(CutError),
    /// The folder exists (kept, not listed, not opened); a later step failed.
    FolderLeft(CutError),
}

impl CreateFailure {
    pub(crate) fn into_reply(self) -> cut_core::VerbResult {
        match self {
            Self::NoFolder(e) => refused_fallback_reply(e, RollbackOutcome::NotCreated),
            Self::FolderLeft(e) => refused_fallback_reply(e, RollbackOutcome::Incomplete),
        }
    }
}
