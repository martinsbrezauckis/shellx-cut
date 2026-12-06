//! Typed terminal failure projection for a capture that cannot publish a project.
//!
//! A failed pre-first-frame portal setup has no checkpoint, source, or
//! `project.json` to recover. The worker therefore publishes this small,
//! contained record before it releases its capture reservation. `screen_record.stop`
//! can return the typed refusal instead of waiting for a project that is
//! intentionally absent.

use std::path::Path;

use cut_core::{error_codes, CutError};
use record_core::RecordError;
use serde::{Deserialize, Serialize};

const TERMINAL_FILE: &str = "capture.terminal.json";
const TERMINAL_SCHEMA: &str = "shellx-cut/screen-record-terminal/1";
const MAX_TERMINAL_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CaptureTerminal {
    schema: String,
    state: TerminalState,
    error: RecordError,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum TerminalState {
    Failed,
}

pub(crate) fn publish_failure(
    project_dir: &Path,
    capture_id: &str,
    error: &RecordError,
) -> Result<(), CutError> {
    let public = super::record_err(error.clone());
    let terminal = CaptureTerminal {
        schema: TERMINAL_SCHEMA.into(),
        state: TerminalState::Failed,
        error: RecordError {
            code: public.code,
            message: public.message,
            cause: public.cause,
            suggested_action: public.suggested_action,
        },
    };
    validate(&terminal)?;
    let bytes = serde_json::to_vec_pretty(&terminal).map_err(|_| publication_refused())?;
    record_recovery::CaptureRoot::for_project(project_dir)
        .and_then(|root| root.publish_new_capture_file(capture_id, TERMINAL_FILE, &bytes))
        .map(|_| ())
        .map_err(|error| match error {
            record_recovery::ManifestError::Io { .. } => {
                projection_error("publish capture terminal failure", error)
            }
            _ => publication_refused(),
        })
}

fn publication_refused() -> CutError {
    CutError::new(
        record_core::error_codes::CAPTURE,
        "The recording failure could not be saved.",
        "The failure record could not be written.",
    )
    .with_suggested_action("Keep the recording folder and give support the recording ID.")
}

pub(crate) fn read_failure(
    project_dir: &Path,
    capture_id: &str,
) -> Result<Option<RecordError>, CutError> {
    let Some(root) = record_recovery::CaptureRoot::open_existing(project_dir)
        .map_err(|error| projection_error("inspect capture terminal failure", error))?
    else {
        return Ok(None);
    };
    let path = root
        .capture_file(capture_id, TERMINAL_FILE)
        .map_err(|error| projection_error("resolve capture terminal failure", error))?;
    let metadata = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(CutError::new(
                error_codes::IO,
                "could not inspect the recording failure",
                "The recording failure could not be read.",
            )
            .with_suggested_action("Check access to the recording folder, then try again."))
        }
        Ok(metadata) => metadata,
    };
    if !record_recovery::is_plain_regular_file(&path)
        .map_err(|error| projection_error("validate capture terminal failure", error))?
    {
        return Err(CutError::new(
            error_codes::IO,
            "the recording failure file cannot be read safely",
            "the recording failure file is a link or is not a regular file",
        )
        .with_suggested_action(
            "Keep the recording folder and report its id to support before trying again.",
        ));
    }
    if metadata.len() > MAX_TERMINAL_BYTES {
        return Err(CutError::new(
            error_codes::IO,
            "the recording failure file is too large",
            "The recording failure file exceeds its safety limit.",
        )
        .with_suggested_action(
            "Keep the named file and report it to support before trying again.",
        ));
    }
    let bytes = std::fs::read(&path).map_err(|_| {
        CutError::new(
            error_codes::IO,
            "could not read the recording failure",
            "The recording failure could not be read.",
        )
        .with_suggested_action("Check access to the recording folder, then try again.")
    })?;
    let terminal: CaptureTerminal = serde_json::from_slice(&bytes).map_err(|_| {
        CutError::new(
            error_codes::IO,
            "the recording failure file is damaged",
            "The recording failure file is damaged.",
        )
        .with_suggested_action(
            "Keep the recording folder and report its id to support before trying again.",
        )
    })?;
    validate(&terminal)?;
    Ok(Some(terminal.error))
}

fn validate(terminal: &CaptureTerminal) -> Result<(), CutError> {
    if terminal.schema != TERMINAL_SCHEMA || terminal.state != TerminalState::Failed {
        return Err(CutError::new(
            error_codes::IO,
            "the recording failure file cannot be understood",
            "the saved recording failure has an unsupported format or state",
        )
        .with_suggested_action(
            "Keep the recording folder and report its id to support before trying again.",
        ));
    }
    if terminal.error.code.trim().is_empty()
        || terminal.error.message.trim().is_empty()
        || terminal.error.cause.trim().is_empty()
    {
        return Err(CutError::new(
            error_codes::IO,
            "the recording failure file is incomplete",
            "the saved failure is missing its code, message, or cause",
        )
        .with_suggested_action(
            "Keep the recording folder and report its id to support before trying again.",
        ));
    }
    Ok(())
}

fn projection_error(_stage: &str, _error: impl std::fmt::Display) -> CutError {
    CutError::new(
        error_codes::IO,
        "could not access the recording failure",
        "The recording failure could not be accessed.",
    )
    .with_suggested_action("Keep the recording folder, check access to it, and report the recording id to support if the problem persists.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_publication_keeps_file_io_and_refuses_duplicate_records() {
        let project = tempfile::tempdir().unwrap();
        let capture_id = "cap_1";
        record_recovery::CaptureRoot::for_project(project.path())
            .unwrap()
            .create_capture_dir(capture_id)
            .unwrap();
        let path = project.path().join("missing-journal");
        let native = RecordError::from(std::fs::File::open(&path).unwrap_err());
        publish_failure(project.path(), capture_id, &native).unwrap();
        let refused = publish_failure(project.path(), capture_id, &native).unwrap_err();
        assert_eq!(refused.code, record_core::error_codes::CAPTURE);
        assert_eq!(refused.message, "The recording failure could not be saved.");
        assert_eq!(refused.cause, "The failure record could not be written.");
        assert_eq!(
            refused.suggested_action.as_deref(),
            Some("Keep the recording folder and give support the recording ID.")
        );
        let stored = read_failure(project.path(), capture_id).unwrap().unwrap();
        let reply = super::super::record_err(stored);
        assert_eq!(reply.code, record_core::error_codes::IO);
        assert_eq!(reply.message, "The recording folder could not be accessed.");
        assert!(!serde_json::to_string(&reply)
            .unwrap()
            .contains("missing-journal"));
    }

    #[test]
    fn stored_terminal_error_cannot_put_marker_text_in_stop_reply() {
        let project = tempfile::tempdir().unwrap();
        let native = RecordError::new(
            "MARKER_RECORD_CODE /private/MARKER_RECORD_ROOT",
            "MARKER_RECORD_MESSAGE /private/MARKER_RECORD_ROOT",
            "MARKER_RECORD_DETAIL",
        )
        .with_action("MARKER_RECORD_ACTION");
        record_recovery::CaptureRoot::for_project(project.path())
            .unwrap()
            .create_capture_dir("cap_1")
            .unwrap();
        publish_failure(project.path(), "cap_1", &native).unwrap();
        let path = project
            .path()
            .join("cache/screen_record/cap_1")
            .join(TERMINAL_FILE);
        assert!(!std::fs::read_to_string(path)
            .unwrap()
            .contains("MARKER_RECORD"));
        let stored = read_failure(project.path(), "cap_1").unwrap().unwrap();
        let public = crate::screen_record::record_err(stored);
        let reply = serde_json::to_string(&public).unwrap();
        assert_eq!(public.code, record_core::error_codes::CAPTURE);
        assert!(!reply.contains("MARKER_RECORD"), "{reply}");
    }
}
