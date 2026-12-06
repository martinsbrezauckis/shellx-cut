//! Bounded local-file facts used while stopping a capture.

use std::{io, path::Path};

use cut_core::{error_codes, CutError};
use serde_json::Value;

/// The engine's capture marker holds a few fields.
const MAX_CAPTURE_MARKER_BYTES: u64 = 1024 * 1024;

pub(super) fn capture_marker_duration(
    marker: &Path,
    capture_id: &str,
) -> Result<Option<u64>, CutError> {
    #[cfg(windows)]
    cut_core::store::plain_file_state_detailed(marker)
        .map_err(|error| capture_file_error(capture_id, error.kind()))?;
    match std::fs::symlink_metadata(marker) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(capture_file_error(capture_id, error.kind())),
        Ok(_) => {
            if !record_recovery::is_plain_regular_file(marker)
                .map_err(|error| capture_file_error(capture_id, manifest_io_kind(error)))?
            {
                return Err(CutError::new(
                    error_codes::IO,
                    "Could not read the capture marker.",
                    "the recording marker is linked or is not a regular file",
                ).with_suggested_action("Keep the recording folder and call screen_record.pending to check for a recoverable take."));
            }
            let read =
                cut_core::store::read_bounded_cache_detailed(marker, MAX_CAPTURE_MARKER_BYTES)
                    .unwrap_or_else(|error| {
                        log_file_error(capture_id, error.kind());
                        cut_core::store::BoundedCacheRead::Unavailable
                    });
            let bytes = match read {
                cut_core::store::BoundedCacheRead::Bytes(bytes) => bytes,
                cut_core::store::BoundedCacheRead::Oversized => {
                    return Err(CutError::new(
                        error_codes::IO,
                        "Could not read the capture marker.",
                        "the capture marker is larger than 1 MiB, so it is not the recorder's",
                    )
                    .with_suggested_action("call screen_record.pending and recover the take if listed; otherwise re-record it"))
                }
                cut_core::store::BoundedCacheRead::Unavailable => {
                    return Err(CutError::new(
                        error_codes::IO,
                        "Could not read the capture marker.",
                        "the capture marker must be a local regular file",
                    )
                    .with_suggested_action("Another program may be using the capture marker. Wait a moment and try again; if it still cannot be read, keep the recording folder and call screen_record.pending."))
                }
            };
            let marker: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            Ok(marker.get("duration_ms").and_then(Value::as_u64))
        }
    }
}

/// A live writer can be between journal appends, so malformed/torn state falls
/// back to the explicit minimum Stop budget.
pub(super) fn capture_started_unix_ms(capture_dir: &Path) -> Option<u64> {
    record_recovery::read_manifest(capture_dir)
        .ok()
        .map(|manifest| manifest.start.started_unix_ms)
        .filter(|started| *started > 0)
}

pub(super) fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub(super) fn local_regular_file_nonempty(path: &Path, capture_id: &str) -> Result<bool, CutError> {
    let metadata = match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(capture_file_error(capture_id, error.kind())),
        Ok(metadata) => metadata,
    };
    if !record_recovery::is_plain_regular_file(path)
        .map_err(|error| capture_file_error(capture_id, manifest_io_kind(error)))?
    {
        return Err(CutError::new(
            error_codes::IO,
            "Could not inspect capture project: the recording file is not a local regular file.",
            "the named recording file is linked or is not a regular file",
        ).with_suggested_action("Keep the recording folder and call screen_record.pending to check for a recoverable take."));
    }
    Ok(metadata.len() > 0)
}

fn manifest_io_kind(error: record_recovery::ManifestError) -> io::ErrorKind {
    match error {
        record_recovery::ManifestError::Io { source, .. } => source.kind(),
        _ => io::ErrorKind::Other,
    }
}

fn log_file_error(capture_id: &str, kind: io::ErrorKind) {
    tracing::warn!(capture_id = %capture_id, io_kind = ?kind, "could not access a recording file");
}

pub(super) fn io_cause(
    subject: &str,
    kind: io::ErrorKind,
    raw_os_error: Option<i32>,
    verb: &str,
) -> String {
    if kind == io::ErrorKind::ResourceBusy || matches!(raw_os_error, Some(32 | 33)) {
        return format!("Another program is currently using {subject}.");
    }
    match kind {
        io::ErrorKind::NotFound => format!("The {subject} could not be found."),
        io::ErrorKind::PermissionDenied => {
            format!("Cut does not have permission to access {subject}.")
        }
        io::ErrorKind::StorageFull => {
            format!("Not enough free disk space is available while {verb} {subject}.")
        }
        io::ErrorKind::ReadOnlyFilesystem => {
            format!("The folder holding {subject} is read-only.")
        }
        io::ErrorKind::TimedOut => format!("An operation on {subject} timed out while {verb}."),
        io::ErrorKind::UnexpectedEof => {
            format!("The {subject} ended before {verb} finished.")
        }
        io::ErrorKind::InvalidData => format!("The {subject} format could not be read."),
        _ => format!("An input/output error occurred while {verb} {subject}."),
    }
}

fn capture_file_error(capture_id: &str, kind: io::ErrorKind) -> CutError {
    log_file_error(capture_id, kind);
    let cause = match kind {
        io::ErrorKind::NotFound => "The recording file is missing or unavailable.",
        io::ErrorKind::PermissionDenied => {
            "Cut does not have permission to read the recording file."
        }
        io::ErrorKind::ResourceBusy => "Another program is currently using the recording file.",
        io::ErrorKind::TimedOut => "Reading the recording file timed out.",
        io::ErrorKind::StorageFull => {
            "Not enough free disk space is available for the recording file."
        }
        io::ErrorKind::ReadOnlyFilesystem => "The recording folder is read-only.",
        _ => "The recording file could not be read due to an input/output error.",
    };
    CutError::new(
        error_codes::IO,
        "Cut could not access a recording file.",
        cause,
    )
    .with_suggested_action(
        "Check that the file is available, then try again or check Health & Recovery.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn hold_without_sharing(path: &std::path::Path) -> std::process::Child {
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        let mut child = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", r#"$f = [IO.File]::Open($env:CUT_TEST_LOCK, 'Open', 'Read', 'None'); [Console]::Out.WriteLine('READY'); [System.Threading.Thread]::Sleep(50); $f.Dispose()"#])
            .env("CUT_TEST_LOCK", path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "READY");
        child
    }

    #[cfg(windows)]
    #[test]
    fn windows_shared_marker_is_read_fifty_times() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".capture.json");
        std::fs::write(&path, br#"{"duration_ms":5000}"#).unwrap();
        let mut wrong = 0;
        for _ in 0..50 {
            let mut holder = hold_without_sharing(&path);
            if !matches!(capture_marker_duration(&path, "cap-test"), Ok(Some(5000))) {
                wrong += 1;
            }
            assert!(holder.wait().unwrap().success());
        }
        println!("marker wrong={wrong}/50");
        assert_eq!(wrong, 0);
    }

    #[test]
    fn an_oversized_capture_marker_is_refused_unread() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join(".capture.json");
        let mut body = br#"{"duration_ms":5000}"#.to_vec();
        std::fs::write(&marker, &body).unwrap();
        assert_eq!(
            capture_marker_duration(&marker, "cap-test").unwrap(),
            Some(5000)
        );
        // The same marker followed by whitespace, one byte over the limit.
        body.resize(MAX_CAPTURE_MARKER_BYTES as usize + 1, b' ');
        std::fs::write(&marker, &body).unwrap();
        let error = capture_marker_duration(&marker, "cap-test").unwrap_err();
        assert!(error.cause.contains("1 MiB"), "{error:?}");
    }

    #[test]
    fn capture_file_error_maps_io_kind_to_distinct_fixed_cause() {
        for (kind, fragment) in [
            (io::ErrorKind::NotFound, "missing"),
            (io::ErrorKind::PermissionDenied, "permission"),
            (io::ErrorKind::Other, "input/output"),
        ] {
            let err = capture_file_error("cap-io", kind);
            assert_eq!(err.code, error_codes::IO);
            assert_eq!(err.message, "Cut could not access a recording file.");
            assert_ne!(err.cause, err.message);
            assert!(err.cause.to_lowercase().contains(fragment), "{err:?}");
            assert!(
                err.suggested_action
                    .as_deref()
                    .is_some_and(|a| a.contains("Health & Recovery")),
                "{err:?}"
            );
        }
    }
}

/// What the recorder wrote about a take saved with a problem
/// (`capture-notes.json`); empty for an exact take or an unreadable file.
pub(super) fn capture_notes(capture_dir: &Path) -> Vec<String> {
    let path = capture_dir.join(record_capture::CAPTURE_NOTES_FILE);
    if !record_recovery::is_plain_regular_file(&path).unwrap_or(false) {
        return Vec::new();
    }
    let cut_core::store::BoundedCacheRead::Bytes(bytes) =
        cut_core::store::read_bounded_cache(&path, 64 * 1024)
    else {
        return Vec::new();
    };
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if value.get("schema").and_then(Value::as_str) != Some(record_capture::CAPTURE_NOTES_SCHEMA) {
        return Vec::new();
    }
    value
        .get("notes")
        .and_then(Value::as_array)
        .map(|notes| {
            notes
                .iter()
                .filter_map(Value::as_str)
                .map(record_capture::public_capture_note)
                .collect()
        })
        .unwrap_or_default()
}

/// The same notes for an agent, as the envelope's non-fatal warnings.
pub(super) fn notes_as_warnings(notes: &[String]) -> Vec<cut_core::VerbWarning> {
    notes
        .iter()
        .map(|note| cut_core::VerbWarning {
            code: "recording_saved_with_problem".into(),
            message: note.clone(),
            detail: serde_json::Map::new(),
        })
        .collect()
}
