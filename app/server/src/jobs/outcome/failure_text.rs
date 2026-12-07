//! The one place where a job's error becomes the text of a failed-job record.
//!
//! Error-text rule (0.6.204): a failed job's `message` and `cause` carry fixed
//! sentences chosen by Cut, never the words of a tool, the operating system or
//! a helper program, and never a path. The error CODE, the clip, the position,
//! the named requirement and the suggested action stay as the owner of the
//! error wrote them.
//!
//! Mapping is by PROVENANCE, not by code. The place that puts outside words
//! into an error says so with a typed, never-serialized [`ErrorMarker`]; this
//! boundary replaces only what is marked, so a sentence Cut wrote itself (for
//! example "The export produced an empty file") reaches the failed job word
//! for word:
//!
//! - [`ErrorMarker::OutsideText`]: `message` and `cause` are replaced by one
//!   fixed sentence each, chosen by the error code (`ffmpeg`, `io`, `sidecar`,
//!   otherwise a general one). Set where tool stderr, an operating-system
//!   error, helper output or a parser's words are put into the error.
//! - [`ErrorMarker::OutsideCause`]: the same, for `cause` only; the message is
//!   Cut's own sentence and stays.
//! - [`ErrorMarker::PathInText`]: Cut's sentences stay; only the named path is
//!   replaced by "the file", in both fields.
//! - [`ErrorMarker::PathInTextOutsideCause`]: Cut's message stays with the
//!   named path replaced by "the file"; the cause (outside words) is replaced
//!   by the fixed cause sentence.
//! - [`ErrorMarker::FilePathInCause`] (`unreadable_media`): the message names
//!   the file by name (the person's own file) and stays; the path in the cause
//!   is replaced, Cut's reason after it stays.
//! - [`ErrorMarker::ProbeRejected`]: already fixed sentences; unchanged.
//! - An `io` error carrying an [`cut_core::error::IoDiagnostic`] came from
//!   `From<std::io::Error>` or `CutError::file_operation`. Both write Cut's
//!   own message (`File operation failed`, `Could not <operation> '<path>'`)
//!   and put the operating system's words into the cause only, so only the
//!   cause is replaced, as with `OutsideCause`. `file_operation` also sets
//!   `PathInTextOutsideCause`, whose boundary drops the quoted path tail.
//! - No marker: Cut's own text; unchanged.
//!
//! What this does and does not guarantee. It guarantees fixed text only for
//! errors whose outside text is marked where it enters. A producer that puts
//! outside text into an unmarked error is a defect of that producer and is NOT
//! caught here; the list of marked sites covers the `ffmpeg` constructors of the
//! media crate, the perception sidecar, the speaker-identification job and the
//! job routes that carry the marker. The marker is in-process only: an error
//! that was written to disk and read back has no marker. This boundary covers
//! only a job's `error`; the `result` payload (import warnings, queue results,
//! `verification_error` other than the sound check) and failed records saved
//! by an older build are NOT remapped here.
//!
//! A log line about the replaced text carries the job id and the code only.

use cut_core::{error_codes, CutError, ErrorMarker};

#[path = "failure_text/result_and_legacy.rs"]
mod result_and_legacy;

pub(crate) use result_and_legacy::{
    for_job_result_error, for_stored_error, job_result_error_value, remap_saved_job_record,
    sanitize_job_result, warning_from_error,
};

const FFMPEG_MESSAGE: &str = "The video tool could not finish this job";
const FFMPEG_CAUSE: &str = "The video tool stopped before the work was complete.";
const IO_MESSAGE: &str = "Cut could not read or write a file for this job";
const IO_CAUSE: &str = "The computer refused or failed a file operation the job needed.";
const SIDECAR_MESSAGE: &str = "The analysis helper could not finish this job";
const SIDECAR_CAUSE: &str = "The analysis helper stopped before the work was complete.";
const GENERAL_MESSAGE: &str = "Cut could not finish this job";
const GENERAL_CAUSE: &str =
    "A tool or the computer reported a problem before the work was complete.";
const THE_FILE: &str = "the file";

/// The fixed sentences that stand in for outside text under `code`.
fn fixed_for(code: &str) -> (&'static str, &'static str) {
    match code {
        error_codes::FFMPEG => (FFMPEG_MESSAGE, FFMPEG_CAUSE),
        error_codes::IO => (IO_MESSAGE, IO_CAUSE),
        error_codes::SIDECAR => (SIDECAR_MESSAGE, SIDECAR_CAUSE),
        _ => (GENERAL_MESSAGE, GENERAL_CAUSE),
    }
}

fn clear_provenance(mut error: CutError) -> CutError {
    error.marker = None;
    error.io_diagnostic = None;
    error
}

/// Map `error` to the text a failed job may carry.
pub(crate) fn for_failed_job(job_id: &str, mut error: CutError) -> CutError {
    let outside = match &error.marker {
        Some(ErrorMarker::ProbeRejected) => return clear_provenance(error),
        Some(ErrorMarker::OutsideText) => true,
        Some(ErrorMarker::OutsideCause) => {
            tracing::warn!(
                job_id,
                code = error.code.as_str(),
                "job failed; outside text dropped"
            );
            error.cause = fixed_for(&error.code).1.into();
            return clear_provenance(error);
        }
        Some(ErrorMarker::PathInText(path)) => {
            if !path.is_empty() {
                error.message = error.message.replace(&**path, THE_FILE);
                error.cause = error.cause.replace(&**path, THE_FILE);
            }
            return clear_provenance(error);
        }
        Some(ErrorMarker::PathInTextOutsideCause(path)) => {
            // Cut's sentence stays without the path; only the cause is outside.
            if !path.is_empty() {
                // `CutError::file_operation` ends its sentence with the quoted
                // path ("Could not save the project file '/p/project.json'"):
                // drop that tail whole instead of leaving "'the file'".
                let tail = format!(" '{path}'");
                error.message = match error.message.strip_suffix(tail.as_str()) {
                    Some(sentence) => sentence.to_string(),
                    None => error.message.replace(&**path, THE_FILE),
                };
            }
            error.cause = fixed_for(&error.code).1.into();
            tracing::warn!(
                job_id,
                code = error.code.as_str(),
                "job failed; outside text dropped"
            );
            return clear_provenance(error);
        }
        Some(ErrorMarker::FilePathInCause(path)) => {
            // Only the path goes; the sentences Cut put around it stay.
            if !path.is_empty() {
                error.cause = error.cause.replace(&**path, THE_FILE);
            }
            return clear_provenance(error);
        }
        None => {
            if error.code == error_codes::IO && error.io_diagnostic.is_some() {
                // An error saved without its marker, or one built by the bare
                // `From<io::Error>`: its message is Cut's fixed sentence, its
                // cause is the operating system's. Only the cause goes.
                tracing::warn!(
                    job_id,
                    code = error.code.as_str(),
                    "job failed; outside text dropped"
                );
                error.cause = fixed_for(&error.code).1.into();
            }
            return clear_provenance(error);
        }
    };
    if outside {
        tracing::warn!(
            job_id,
            code = error.code.as_str(),
            "job failed; outside text dropped"
        );
        let (message, cause) = fixed_for(&error.code);
        error.message = message.into();
        error.cause = cause.into();
    }
    clear_provenance(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARKER: &str = "FX204_MARKER /secret/dir/clip.mp4 os error 2";

    fn with_context(error: CutError) -> CutError {
        error
            .with_clip("c1")
            .with_at_ms(40)
            .with_suggested_action("Do this next.")
    }

    #[test]
    fn marked_outside_text_becomes_one_fixed_sentence_per_code() {
        for (code, message, cause) in [
            (error_codes::FFMPEG, FFMPEG_MESSAGE, FFMPEG_CAUSE),
            (error_codes::IO, IO_MESSAGE, IO_CAUSE),
            (error_codes::SIDECAR, SIDECAR_MESSAGE, SIDECAR_CAUSE),
            (error_codes::JOB_FAILED, GENERAL_MESSAGE, GENERAL_CAUSE),
        ] {
            let error = with_context(
                CutError::new(code, format!("failed on {MARKER}"), MARKER).with_outside_text(),
            );
            let mapped = for_failed_job("job-1", error);
            assert_eq!(mapped.code, code);
            assert_eq!(mapped.message, message);
            assert_eq!(mapped.cause, cause);
            assert_eq!(mapped.clip_id.as_deref(), Some("c1"));
            assert_eq!(mapped.at_ms, Some(40));
            assert_eq!(mapped.suggested_action.as_deref(), Some("Do this next."));
        }
    }

    #[test]
    fn outside_cause_keeps_cuts_message_and_replaces_only_the_cause() {
        let error = with_context(
            CutError::new(
                error_codes::SIDECAR,
                "The prepared runtime cannot run",
                format!("import failed: {MARKER}"),
            )
            .with_outside_cause(),
        );
        let mapped = for_failed_job("job-1", error);
        assert_eq!(mapped.message, "The prepared runtime cannot run");
        assert_eq!(mapped.cause, SIDECAR_CAUSE);
        assert_eq!(mapped.suggested_action.as_deref(), Some("Do this next."));
    }

    /// A missing tool carries no outside words (the OS spawn error is logged
    /// at the producer), so the failed job keeps Cut's whole text.
    #[test]
    fn a_missing_tool_keeps_cuts_message_cause_code_and_action() {
        let error = with_context(cut_media::tool_setup::missing_tool_error("ffprobe"));
        let mapped = for_failed_job("job-1", error.clone());
        assert_eq!(mapped, error);
        assert_eq!(mapped.code, error_codes::TOOL_MISSING);
        assert_eq!(mapped.message, "ffprobe is not installed");
        assert_eq!(mapped.suggested_action.as_deref(), Some("Do this next."));
    }

    /// 0.6.204 integration: a timeout or stall whose process cleanup failed.
    /// The cleanup error is logged, not put into the error: the job record
    /// keeps Cut's timeout or stall cause word for word and no OS diagnostic.
    #[test]
    fn a_timeout_or_stall_with_a_failed_cleanup_keeps_cuts_cause_and_no_os_diagnostic() {
        const OS: &str = "FX204_CLEANUP_OS_DIAGNOSTIC /secret/dir/reaper os error 5";
        for (message, cause) in [
            (
                "operation timed out",
                "ffmpeg render: the operation-wide deadline elapsed",
            ),
            (
                "render stalled",
                "ffmpeg render: its output stopped at 4.0 s",
            ),
        ] {
            let error = CutError::new(error_codes::FFMPEG, message, cause)
                .with_suggested_action("reduce the render scope or retry");
            cut_media::ffmpeg::attach_cleanup_failure(&error, &std::io::Error::other(OS));
            let mapped = for_failed_job("job-1", error);
            assert_eq!(mapped.code, error_codes::FFMPEG);
            assert_eq!(mapped.message, message, "{mapped:?}");
            assert_eq!(mapped.cause, cause, "{mapped:?}");
            let seen = format!("{mapped:?}");
            assert!(
                !seen.contains("FX204_CLEANUP")
                    && !seen.contains("secret")
                    && !seen.contains("os error"),
                "{seen}"
            );
            assert_eq!(
                mapped.suggested_action.as_deref(),
                Some("reduce the render scope or retry")
            );
        }
    }

    #[test]
    fn an_operating_system_io_error_is_mapped_without_a_marker() {
        let error = CutError::from(std::io::Error::from_raw_os_error(2));
        assert!(error.io_diagnostic.is_some());
        let mapped = for_failed_job("job-1", error);
        // Cut's own message stays; only the operating system's cause goes.
        assert_eq!(
            (mapped.message.as_str(), mapped.cause.as_str()),
            ("File operation failed", IO_CAUSE)
        );
        assert!(mapped.suggested_action.is_some());
    }

    #[test]
    fn a_failed_file_operation_keeps_cuts_sentence_and_drops_path_and_os_words() {
        let error = with_context(CutError::file_operation(
            "save the project file",
            std::path::Path::new("/secret/dir/project.json"),
            std::io::Error::from_raw_os_error(13),
        ));
        let mapped = for_failed_job("job-1", error);
        assert_eq!(mapped.message, "Could not save the project file");
        assert_eq!(mapped.cause, IO_CAUSE);
        assert_eq!(mapped.suggested_action.as_deref(), Some("Do this next."));
        // What the job record shows: the serialized error (the in-process
        // marker, which holds the path, is never serialized).
        let seen = serde_json::to_string(&mapped).unwrap();
        assert!(
            !seen.contains("secret") && !seen.contains("os error"),
            "{seen}"
        );
    }

    #[test]
    fn text_cut_wrote_itself_passes_unchanged_whatever_the_code() {
        for code in [
            error_codes::FFMPEG,
            error_codes::IO,
            error_codes::SIDECAR,
            error_codes::JOB_FAILED,
            error_codes::NOT_FOUND,
            error_codes::TOOL_MISSING,
            error_codes::RENDER_STALLED,
            error_codes::NOT_ENOUGH_SPACE,
        ] {
            let error = with_context(CutError::new(
                code,
                "The export produced an empty file",
                "the temporary export file contains no data",
            ));
            assert_eq!(for_failed_job("job-1", error.clone()), error, "{code}");
        }
    }

    /// The phase sentence of the setup job stays; the interpreter's words go.
    #[test]
    fn a_setup_import_failure_keeps_its_phase_sentence_through_the_boundary() {
        let error = crate::perception_setup::transcription_import_failure(
            std::path::Path::new("/fx204r5-secret-dir/python"),
            "base",
            "the base transcription environment",
            "ImportError: FX204R5_INTERPRETER_LINE",
        );
        let mapped = for_failed_job("job-1", error);
        assert_eq!(
            mapped.message,
            "the base perception environment cannot import the transcription engine"
        );
        assert_eq!(mapped.code, error_codes::SIDECAR);
        assert_eq!(mapped.cause, SIDECAR_CAUSE);
        assert_eq!(
            mapped.suggested_action.as_deref(),
            Some("Choose Install captions again to rebuild the base transcription environment")
        );
        let seen = format!("{mapped:?}");
        assert!(
            !seen.contains("FX204R5") && !seen.contains("fx204r5"),
            "{seen}"
        );
    }

    /// A real ffmpeg that exits with a status: Cut's phrase stays, the native
    /// status and the stderr (which names the input file) go. Unix only: the
    /// Windows test guests carry no ffmpeg (the constructor is covered in
    /// `cut-media`).
    #[cfg(unix)]
    #[test]
    fn a_real_ffmpeg_exit_keeps_cuts_phrase_and_drops_status_and_stderr() {
        let args: Vec<String> = ["-i", "/fx204r5-secret-dir/missing.mp4", "-f", "null", "-"]
            .map(String::from)
            .into();
        let error = cut_media::ffmpeg::run_ffmpeg(&args).expect_err("the input does not exist");
        assert_eq!(error.code, error_codes::FFMPEG, "{error:?}");
        let mapped = for_failed_job("job-1", error);
        assert_eq!(mapped.message, "ffmpeg exited with an error");
        assert_eq!(mapped.cause, FFMPEG_CAUSE);
        let seen = format!("{mapped:?}");
        assert!(
            !seen.contains("fx204r5") && !seen.contains("status"),
            "{seen}"
        );
        assert!(mapped.suggested_action.is_some(), "{mapped:?}");
    }

    #[test]
    fn a_typed_probe_rejection_keeps_its_fixed_sentences() {
        let error = CutError::new(error_codes::FFMPEG, "Fixed message", "Fixed cause.")
            .with_marker(ErrorMarker::ProbeRejected);
        assert_eq!(for_failed_job("job-1", error.clone()), error);
    }

    #[test]
    fn a_named_path_is_replaced_in_both_fields_and_cuts_words_stay() {
        let error = with_context(
            CutError::new(
                error_codes::FFMPEG,
                "/secret/dir/clip.mp4 has no measurable duration",
                "ffprobe found no duration in /secret/dir/clip.mp4",
            )
            .with_path_in_text(std::path::Path::new("/secret/dir/clip.mp4")),
        );
        let mapped = for_failed_job("job-1", error);
        assert_eq!(mapped.message, "the file has no measurable duration");
        assert_eq!(mapped.cause, "ffprobe found no duration in the file");
        assert_eq!(mapped.suggested_action.as_deref(), Some("Do this next."));
    }

    #[test]
    fn an_unreadable_file_loses_the_path_from_its_cause_only() {
        let error = CutError::new(
            error_codes::UNREADABLE_MEDIA,
            "clip.mp4 cannot be used",
            "/secret/dir/clip.mp4: reason; the import was undone",
        )
        .with_marker(ErrorMarker::FilePathInCause("/secret/dir/clip.mp4".into()));
        let mapped = for_failed_job("job-1", error);
        assert_eq!(mapped.message, "clip.mp4 cannot be used");
        assert_eq!(mapped.cause, "the file: reason; the import was undone");
        // A damaged-picture refusal already has a fixed cause and no marker.
        let fixed = CutError::new(
            error_codes::UNREADABLE_MEDIA,
            "m",
            "Cut could not decode a complete picture frame.",
        );
        assert_eq!(for_failed_job("job-1", fixed.clone()), fixed);
    }

    #[test]
    fn the_marker_is_never_serialized_or_read_back() {
        let error = CutError::new(error_codes::FFMPEG, "m", "c").with_outside_text();
        let json = serde_json::to_string(&error).unwrap();
        assert!(
            !json.contains("marker") && !json.contains("Outside"),
            "{json}"
        );
        let back: CutError = serde_json::from_str(&json).unwrap();
        assert_eq!(back.marker, None);
    }

    #[test]
    fn a_path_in_the_message_and_an_outside_cause_keep_cuts_sentence() {
        let error = with_context(
            CutError::new(
                error_codes::FFMPEG,
                "The mask image /secret/dir/m.png could not be saved",
                "No space left on device (os error 28)",
            )
            .with_path_in_text_outside_cause(std::path::Path::new("/secret/dir/m.png")),
        );
        let mapped = for_failed_job("job-1", error);
        assert_eq!(mapped.message, "The mask image the file could not be saved");
        assert_eq!(mapped.cause, FFMPEG_CAUSE);
        assert_eq!(mapped.code, error_codes::FFMPEG);
        assert_eq!(mapped.suggested_action.as_deref(), Some("Do this next."));
    }

    /// The real mask producer, not a hand-built error: its folder cannot be
    /// created, so the OS error and the temp path are in the raw error; the
    /// failed job keeps Cut's sentence (path replaced) and its action.
    #[test]
    fn a_mask_that_cannot_be_written_keeps_cuts_sentence_without_the_path() {
        use cut_core::{ClipMask, MaskShape};
        let dir = tempfile::tempdir().unwrap();
        let file_parent = dir.path().join("fx204-secret-dir");
        std::fs::write(&file_parent, b"file").unwrap();
        let out = file_parent.join("sub").join("m.png");
        let mask = ClipMask {
            shape: MaskShape::Rect,
            points: vec![[0.25, 0.25], [0.75, 0.75]],
            feather: 0.0,
            invert: false,
            effect: cut_core::MaskEffect::Blur,
            strength: None,
            range_ms: None,
            track: None,
            regions: Vec::new(),
        };
        let raw = cut_media::mask::bake_mask_png(&mask, 16, 16, &out).unwrap_err();
        assert!(raw.message.contains("fx204-secret-dir"), "{raw:?}");
        let mapped = for_failed_job("job-1", raw);
        let text = format!("{} {}", mapped.message, mapped.cause);
        assert!(!text.contains("fx204-secret-dir"), "{text}");
        assert!(!text.contains("os error"), "{text}");
        assert_eq!(
            mapped.message,
            "The mask folder the file could not be created"
        );
        assert_eq!(mapped.code, error_codes::FFMPEG);
        assert_eq!(
            mapped.suggested_action.as_deref(),
            Some("Check access and free space in the reported folder, then apply the mask again.")
        );
    }
}
