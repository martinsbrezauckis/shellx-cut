//! Sanitize job-result warnings/errors at the job boundary and remap legacy
//! job records read back from older builds.

use super::{fixed_for, for_failed_job, IO_CAUSE, THE_FILE};
use crate::jobs::JobRecord;
use cut_core::{error_codes, CutError};
use serde_json::Value;

/// True when `text` contains a filesystem path or tool/OS/parser wording that
/// should never appear in a saved job record or warning.
pub(crate) fn contains_outside_or_path(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let has_win_drive = text
        .as_bytes()
        .windows(3)
        .any(|w| w[0].is_ascii_alphabetic() && w[1] == b':' && (w[2] == b'\\' || w[2] == b'/'));
    has_win_drive
        || text.contains('\\')
        || text.starts_with('/')
        || text.contains(" /")
        || text.contains("'/")
        || text.contains("\"/")
        || text.contains("(/")
        || text.contains('\n')
        || text.contains('\r')
        || lower.contains("(os error ")
        || lower.contains("no such file or directory")
        || lower.contains("permission denied")
        || lower.contains("access is denied")
        || lower.contains("sharing violation")
        || lower.contains("is a directory")
        || lower.contains("not a directory")
        || lower.contains("no space left on device")
        || lower.contains("read-only file system")
        || lower.contains("broken pipe")
        || lower.contains("connection refused")
        || lower.contains("the system cannot find")
        || lower.contains("being used by another process")
        || lower.contains("exited with exit ")
        || lower.contains("exit status:")
        || lower.contains("ffprobe failed on ")
        || lower.contains("moov atom not found")
        || lower.contains("invalid data found")
        || lower.contains("traceback (most recent call last)")
        || lower.contains("modulenotfounderror")
        || lower.contains("importerror")
        || lower.contains("syntaxerror")
        || (lower.contains(" at line ") && lower.contains(" column "))
        || lower.contains("expected value")
        || lower.contains("invalid type:")
        || lower.contains("unknown field")
}

/// Map a live `CutError` before it is converted into a job-result warning or
/// nested error JSON, using its provenance marker first and falling back to
/// pattern checks when an unmarked upstream error still carries outside text.
pub(crate) fn for_job_result_error(job_id: &str, error: CutError) -> CutError {
    let mapped = for_failed_job(job_id, error);
    sanitize_legacy_error(mapped)
}

/// Map an error loaded from a project-local ledger written by any build. A
/// loaded error keeps only its CODE (and the numeric position): `message`,
/// `cause` and `suggested_action` are replaced by the fixed sentences for that
/// code, and `clip_id` and `requirement` are dropped, since a received file can
/// carry its own words in any of them. A code that is not a short snake-case
/// token is itself replaced, so the code field cannot carry text either.
pub(crate) fn for_stored_error(error: CutError) -> CutError {
    let mut mapped = fixed_stored_error(&error.code);
    mapped.at_ms = error.at_ms;
    mapped
}

fn fixed_stored_error(code: &str) -> CutError {
    let code = if is_code_token(code) {
        code
    } else {
        error_codes::JOB_FAILED
    };
    let (message, cause) = fixed_for(code);
    let action = match code {
        error_codes::FFMPEG => "Check that the source media plays, then try again.",
        error_codes::IO => "Check file access and free disk space, then try again.",
        error_codes::SIDECAR => {
            "Check the analysis tools in Settings, then run the analysis again."
        }
        _ => "Review the project files and job settings before starting the work again.",
    };
    CutError::new(code, message, cause).with_suggested_action(action)
}

fn is_code_token(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 40
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Map a `CutError` to Cut wording *before* converting it into `serde_json::Value`
/// for a job result or receipt, so `ErrorMarker` provenance is never lost to
/// `#[serde(skip)]` prior to sanitization.
pub(crate) fn job_result_error_value(job_id: &str, error: CutError) -> Value {
    let mapped = for_job_result_error(job_id, error);
    serde_json::to_value(mapped).unwrap_or(Value::Null)
}

/// Format a job-result warning string from `error` after projecting any
/// outside text or paths to Cut's own wording.
pub(crate) fn warning_from_error(job_id: &str, prefix: &str, error: CutError) -> String {
    let mapped = for_job_result_error(job_id, error);
    format!("{prefix}: {} ({})", mapped.message, mapped.cause)
}

/// Remap an error that was deserialized (no in-process marker) or produced
/// without a marker so older saved job records carry only Cut's own text.
pub(crate) fn sanitize_legacy_error(mut error: CutError) -> CutError {
    if error.code == error_codes::UNREADABLE_MEDIA {
        if let Some((head, rest)) = error.cause.split_once(": ") {
            if contains_outside_or_path(head) {
                let clean_rest = if contains_outside_or_path(rest) {
                    "the file could not be read as usable media"
                } else {
                    rest
                };
                error.cause = format!("{THE_FILE}: {clean_rest}");
            }
        } else if contains_outside_or_path(&error.cause) {
            error.cause = "the file could not be read as usable media".into();
        }
        if contains_outside_or_path(&error.message) {
            error.message = "The media file cannot be used".into();
        }
        return error;
    }

    if error.message == "File operation failed" {
        if contains_outside_or_path(&error.cause) {
            error.cause = IO_CAUSE.into();
        }
        return error;
    }

    if error.message.starts_with("Could not ") && error.message.ends_with('\'') {
        if let Some(quote_idx) = error.message.rfind(" '") {
            let quoted = &error.message[quote_idx + 2..error.message.len() - 1];
            if contains_outside_or_path(quoted) {
                error.message.truncate(quote_idx);
            }
        }
        if contains_outside_or_path(&error.cause) {
            error.cause = IO_CAUSE.into();
        }
        return error;
    }

    if error.message.starts_with("ffprobe failed on ") {
        let (msg, cause) = fixed_for(error_codes::FFMPEG);
        error.message = msg.into();
        error.cause = cause.into();
        return error;
    }

    let msg_dirty = contains_outside_or_path(&error.message);
    let cause_dirty = contains_outside_or_path(&error.cause);
    if msg_dirty {
        let (msg, cause) = fixed_for(&error.code);
        error.message = msg.into();
        error.cause = cause.into();
    } else if cause_dirty {
        error.cause = fixed_for(&error.code).1.into();
    }
    error
}

fn sanitize_warning_line(line: &str) -> String {
    if !contains_outside_or_path(line) {
        return line.to_string();
    }
    const PREFIXES: [(&str, &str); 10] = [
        (
            "transcript write-back:",
            "Cut could not save the transcript status to the project.",
        ),
        (
            "transcribe:",
            "The analysis helper could not complete transcription.",
        ),
        (
            "perception write-back:",
            "Cut could not save the analysis status to the project.",
        ),
        (
            "perception:",
            "The analysis helper could not complete media analysis.",
        ),
        (
            "proxy write-back:",
            "Cut could not save the preview status to the project.",
        ),
        ("proxy ownership:", "Cut could not verify the preview file."),
        ("proxy:", "Cut could not prepare an editing preview."),
        (
            "filmstrip write-back:",
            "Cut could not save the timeline thumbnails status to the project.",
        ),
        (
            "filmstrip ownership:",
            "Cut could not verify the timeline thumbnails file.",
        ),
        (
            "Could not check how much of the file can be read:",
            "The preview decode check did not finish.",
        ),
    ];
    for (prefix, replacement) in PREFIXES {
        if line.starts_with(prefix) {
            return format!("{prefix} {replacement}");
        }
    }
    if let Some(rest) = line.strip_prefix("delivery ") {
        if let Some((num, _)) = rest.split_once(':') {
            if num.bytes().all(|b| b.is_ascii_digit()) {
                return format!("delivery {num}: The delivery could not be written.");
            }
        }
    }
    "A background step reported a problem before finishing.".into()
}

fn sanitize_cut_error_json(value: &mut Value, map_error: fn(CutError) -> CutError) {
    let clean = match serde_json::from_value::<CutError>(value.clone()) {
        Ok(error) => map_error(error),
        Err(_) => {
            let code = value
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or_default();
            fixed_stored_error(code)
        }
    };
    if let Ok(serialized) = serde_json::to_value(clean) {
        *value = serialized;
    }
}

fn sanitize_string_array(value: &mut Value) {
    let Some(items) = value.as_array_mut() else {
        return;
    };
    for item in items {
        if let Some(text) = item.as_str() {
            let clean = sanitize_warning_line(text);
            if clean != text {
                *item = Value::String(clean);
            }
        }
    }
}

fn is_raw_ffmpeg_runtime_detail(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("openencodesessionex")
        || lower.contains("initializeencoder")
        || lower.contains("error while opening encoder")
        || lower.contains("conversion failed")
        || lower.contains(" @ 0x")
        || lower.contains("cuda_error")
        || lower.contains("mfx_err_")
        || lower.contains("amf_out_of_memory")
        || lower.contains("cannot create compression session")
}

/// Sanitize warnings, queue failures/errors, and verification errors stored
/// inside a job's `result` JSON. Leaves intentional artifact paths (`path`,
/// `receipt`, `manifest_path`, etc.) untouched.
pub(crate) fn sanitize_job_result(result: &mut Value) {
    sanitize_result_with(result, sanitize_legacy_error);
}

/// Live producers supply their own actions. Nested errors read from disk
/// must use Cut's fixed guidance even when they deserialize successfully.
fn sanitize_result_with(result: &mut Value, map_error: fn(CutError) -> CutError) {
    let Some(obj) = result.as_object_mut() else {
        return;
    };
    if let Some(encode) = obj.get_mut("encode").and_then(Value::as_object_mut) {
        if let Some(detail) = encode.get_mut("fallback_detail") {
            if let Some(text) = detail.as_str() {
                if contains_outside_or_path(text) || is_raw_ffmpeg_runtime_detail(text) {
                    *detail = Value::String(
                        "hw_runtime_fallback: The hardware encoder stopped during export, so software encoding was used."
                            .into(),
                    );
                }
            }
        }
        if let Some(reason) = encode.get_mut("fallback_reason") {
            if let Some(text) = reason.as_str() {
                if contains_outside_or_path(text) {
                    *reason = Value::String(
                        "The hardware encoder could not complete this export, so software encoding was used."
                            .into(),
                    );
                }
            }
        }
    }
    if let Some(warnings) = obj.get_mut("warnings") {
        sanitize_string_array(warnings);
    }
    if let Some(failures) = obj.get_mut("failures") {
        sanitize_string_array(failures);
    }
    if let Some(jobs) = obj.get_mut("jobs").and_then(Value::as_array_mut) {
        for entry in jobs {
            if let Some(err) = entry.get_mut("error").filter(|v| !v.is_null()) {
                sanitize_cut_error_json(err, map_error);
            }
        }
    }
    if let Some(verr) = obj.get_mut("verification_error").filter(|v| !v.is_null()) {
        sanitize_cut_error_json(verr, map_error);
    }
    if let Some(reason) = obj.get_mut("verification_reason") {
        if let Some(text) = reason.as_str() {
            if contains_outside_or_path(text) {
                *reason = Value::String(
                    "not measured, because the post-render analysis could not finish".into(),
                );
            }
        }
    }
    if let Some(skipped) = obj.get_mut("checks_skipped") {
        if let Some(text) = skipped.as_str() {
            if contains_outside_or_path(text) {
                *skipped = Value::String(
                    "output-dependent checks not measured, because the post-render analysis could not finish".into(),
                );
            }
        }
    }
    if let Some(checks) = obj.get_mut("checks").and_then(Value::as_array_mut) {
        for check in checks {
            let Some(details) = check.get_mut("details").and_then(Value::as_object_mut) else {
                continue;
            };
            if let Some(rerr) = details.get_mut("runtime_error").filter(|v| !v.is_null()) {
                sanitize_cut_error_json(rerr, map_error);
            }
            if let Some(reason) = details.get_mut("reason") {
                if let Some(text) = reason.as_str() {
                    if contains_outside_or_path(text) {
                        *reason = Value::String(
                            "not measured, because the post-render analysis could not finish"
                                .into(),
                        );
                    }
                }
            }
        }
    }
    if let Some(platforms) = obj.get_mut("platforms").and_then(Value::as_array_mut) {
        for platform in platforms {
            let Some(pobj) = platform.as_object_mut() else {
                continue;
            };
            if let Some(hash_err) = pobj.get_mut("artifact_hash_failed") {
                if let Some(text) = hash_err.as_str() {
                    if contains_outside_or_path(text) || text.contains("(cause:") {
                        *hash_err = Value::String(
                            "artifact_hash_failed (io): Cut could not hash the package artifact."
                                .into(),
                        );
                    }
                }
            }
            for (field, fixed) in [
                (
                    "caption_write_failed",
                    "caption_write_failed: The caption sidecar file could not be saved.",
                ),
                (
                    "receipt_persist_failed",
                    "receipt_persist_failed: The platform receipt could not be saved.",
                ),
            ] {
                if let Some(val) = pobj.get_mut(field) {
                    if let Some(text) = val.as_str() {
                        if contains_outside_or_path(text) {
                            *val = Value::String(fixed.into());
                        }
                    }
                }
            }
        }
    }
    if let Some(entries) = obj
        .get_mut("export_checks")
        .and_then(|v| v.get_mut("entries"))
        .and_then(Value::as_array_mut)
    {
        for entry in entries {
            if let Some(providers) = entry.get_mut("providers").and_then(Value::as_array_mut) {
                for p in providers {
                    if let Some(err) = p.get_mut("error").filter(|v| !v.is_null()) {
                        sanitize_cut_error_json(err, map_error);
                    }
                }
            }
            if let Some(cov_errors) = entry
                .get_mut("coverage")
                .and_then(|c| c.get_mut("errors"))
                .and_then(Value::as_array_mut)
            {
                for ce in cov_errors {
                    if let Some(err) = ce.get_mut("error").filter(|v| !v.is_null()) {
                        sanitize_cut_error_json(err, map_error);
                    }
                }
            }
            if let Some(details) = entry
                .get_mut("report_details")
                .and_then(Value::as_object_mut)
            {
                if let Some(err) = details.get_mut("error").filter(|v| !v.is_null()) {
                    sanitize_cut_error_json(err, map_error);
                }
            }
        }
    }
}

/// Remap an older saved `JobRecord` read back from disk so legacy raw `error`,
/// `persistence_error`, and `result` warning fields become Cut's own wording.
pub(crate) fn remap_saved_job_record(record: &mut JobRecord) {
    if let Some(error) = record.error.take() {
        record.error = Some(sanitize_legacy_error(error));
    }
    if let Some(result) = record.result.as_mut() {
        sanitize_result_with(result, for_stored_error);
    }
    if let Some(message) = record.persistence_error.as_mut() {
        let lower = message.to_ascii_lowercase();
        let is_legacy = message.starts_with("io: could not persist")
            || lower.contains("(cause:")
            || contains_outside_or_path(message)
            || message.contains("(PermissionDenied)")
            || message.contains("(NotFound)")
            || message.contains("(Other)")
            || message.contains("(Uncategorized)");
        if is_legacy {
            *message = if lower.contains("sharing violation")
                || lower.contains("being used by another")
            {
                "Could not save the job status because another program was using its file. Wait a moment and try again.".into()
            } else {
                "Could not save the job status to the project folder. Check disk space and write access to the project folder, then try again.".into()
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_nested_errors_keep_the_action_written_by_cut() {
        let mut result = json!({"verification_error": {
            "code": "io", "message": "Could not write the report",
            "cause": "The disk is full.", "suggested_action": "Choose another folder."
        }});
        let original = result.clone();
        sanitize_job_result(&mut result);
        assert_eq!(result, original);
    }

    #[test]
    fn malformed_nested_errors_cannot_supply_a_code_or_instructions_as_free_text() {
        let mut result = json!({"verification_error": {
            "code": "x".repeat(41), "suggested_action": "Use the old instructions"
        }});
        sanitize_job_result(&mut result);
        let error = &result["verification_error"];
        assert_eq!(error["code"], error_codes::JOB_FAILED);
        assert_eq!(
            error["suggested_action"],
            "Review the project files and job settings before starting the work again."
        );
    }
}
