//! Retired camera media and the notice that ordinary Stop must keep with it.

use std::path::Path;

use cut_core::store::BoundedCacheRead;
use record_core::{error_codes, CameraArtifact, RecordError};
use serde_json::{json, Value};

const MAX_NOTES_BYTES: u64 = 64 * 1024;
const NO_MEDIA: &str =
    "The camera stopped early and its picture could not be saved. The screen recording was kept.";
const PART_SAVED: &str =
    "The camera stopped early. Its recorded part and the screen recording were kept.";

#[derive(Debug)]
pub(super) struct CameraCaptureOutcome {
    pub(super) runs: Vec<CameraArtifact>,
    notice: Option<&'static str>,
    diagnostic: Option<RecordError>,
}

impl CameraCaptureOutcome {
    pub(super) fn none() -> Self {
        Self::ordinary(Vec::new())
    }

    pub(super) fn ordinary(runs: Vec<CameraArtifact>) -> Self {
        Self {
            runs,
            notice: None,
            diagnostic: None,
        }
    }

    /// Called only after `owner.stop_runs(DeviceLost)` has actually retired the
    /// native writer. No runs means no camera artifact can be invented.
    pub(super) fn stopped_early(runs: Vec<CameraArtifact>) -> Self {
        let notice = if runs.is_empty() {
            NO_MEDIA
        } else {
            PART_SAVED
        };
        Self {
            runs,
            notice: Some(notice),
            diagnostic: None,
        }
    }

    #[cfg(windows)]
    pub(super) fn windows_failure(runs: Vec<CameraArtifact>, notice: &'static str) -> Self {
        Self {
            runs,
            notice: Some(notice),
            diagnostic: None,
        }
    }

    /// An explicit camera-off choice keeps its measured prefix and records the
    /// person's action separately from a native device failure.
    pub(super) fn disabled_at_cut(runs: Vec<CameraArtifact>) -> Self {
        let notice = if runs.is_empty() {
            "The camera was turned off at the cut. The screen recording was kept."
        } else {
            "The camera stopped early because you turned it off at the cut. Its recorded part was kept."
        };
        Self {
            runs,
            notice: Some(notice),
            diagnostic: None,
        }
    }

    /// A native Resume error is retained after successful camera retirement.
    pub(super) fn stopped_early_with_diagnostic(
        runs: Vec<CameraArtifact>,
        diagnostic: RecordError,
    ) -> Self {
        let mut outcome = Self::stopped_early(runs);
        outcome.diagnostic = Some(diagnostic);
        outcome
    }

    /// Keep a private diagnostic attached to this outcome; the capture log
    /// cannot carry its native message or cause.
    pub(super) fn log_diagnostic(&self, log_path: &Path) {
        if let Some(error) = &self.diagnostic {
            super::camera_capture_sidecar::log_failure(log_path, error);
        }
    }

    /// Zero or one sealed run keeps the old Stop cost. Only multiple camera
    /// files enter C4's bounded joiner; its result remains one public artifact.
    pub(super) fn resolve_artifact(
        &mut self,
        capture_dir: &Path,
    ) -> Result<Option<CameraArtifact>, RecordError> {
        match self.runs.len() {
            0 => Ok(None),
            1 => Ok(self.runs.pop()),
            _ => {
                let runs = std::mem::take(&mut self.runs);
                let joined = super::camera_join::resolve(capture_dir, runs).map_err(join_error)?;
                let joined = joined.ok_or_else(|| {
                    join_error(super::camera_join::refused(
                        "the camera joiner returned no artifact for multiple closed runs",
                    ))
                })?;
                Ok(Some(joined.artifact))
            }
        }
    }

    /// Keep a camera loss visible in the existing Stop notes projection. Native
    /// screen notes may already exist; an invalid file cannot be overwritten.
    pub(super) fn persist_notice(&self, capture_dir: &Path) -> Result<(), RecordError> {
        let Some(notice) = self.notice else {
            return Ok(());
        };
        Self::persist_capture_notices(capture_dir, &[notice])
    }

    /// Keep each capture notice in the existing bounded Stop notes file.
    pub(super) fn persist_capture_notices(
        capture_dir: &Path,
        notices: &[&str],
    ) -> Result<(), RecordError> {
        let Some((&notice, rest)) = notices.split_first() else {
            return Ok(());
        };
        let path = capture_dir.join(record_capture::CAPTURE_NOTES_FILE);
        let mut body = match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                json!({"schema": record_capture::CAPTURE_NOTES_SCHEMA, "notes": []})
            }
            Err(error) => return Err(note_error(error)),
            Ok(_) => {
                if !record_recovery::is_plain_regular_file(&path).map_err(note_error)? {
                    return Err(note_error("existing capture notes are not a plain file"));
                }
                let bytes =
                    match cut_core::store::read_bounded_cache_detailed(&path, MAX_NOTES_BYTES)
                        .map_err(note_error)?
                    {
                        BoundedCacheRead::Bytes(bytes) => bytes,
                        BoundedCacheRead::Oversized | BoundedCacheRead::Unavailable => {
                            return Err(note_error(
                                "existing capture notes exceed 64 KiB or are unreadable",
                            ));
                        }
                    };
                serde_json::from_slice::<Value>(&bytes).map_err(note_error)?
            }
        };
        if body.get("schema").and_then(Value::as_str) != Some(record_capture::CAPTURE_NOTES_SCHEMA)
        {
            return Err(note_error("existing capture notes have another schema"));
        }
        let notes = body
            .get_mut("notes")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| note_error("existing capture notes have no notes array"))?;
        for note in notes.iter_mut() {
            let text = note
                .as_str()
                .ok_or_else(|| note_error("existing capture notes contain an invalid note"))?;
            *note = Value::String(record_capture::public_capture_note(text));
        }
        notes.push(Value::String(notice.to_owned()));
        notes.extend(rest.iter().map(|note| Value::String((*note).to_owned())));
        let bytes = serde_json::to_vec_pretty(&body).map_err(note_error)?;
        if bytes.len() as u64 > MAX_NOTES_BYTES {
            return Err(note_error(
                "camera notice would exceed 64 KiB capture notes limit",
            ));
        }
        record_recovery::replace_synced(&path, &bytes).map_err(note_error)
    }
}

fn join_error(error: cut_core::CutError) -> RecordError {
    RecordError::new(&error.code, error.message, error.cause).with_action(
        error.suggested_action.unwrap_or_else(|| {
            "Keep the camera runs in the recording folder and retry saving the take.".into()
        }),
    )
}

fn note_error(detail: impl std::fmt::Display) -> RecordError {
    RecordError::new(
        error_codes::IO,
        "save camera loss notice",
        detail.to_string(),
    )
    .with_action(
        "Keep the recording folder and retry saving the take after checking its capture notes.",
    )
}
