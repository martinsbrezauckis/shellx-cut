//! Bounds and immutable metadata for one completed gated camera file.

use record_core::{error_codes, RecordError, Result};

use super::ffi::NativeClosedFile;
use crate::macos_camera_finalization::MacCameraStage;
use crate::macos_camera_movie_timing::NativeMovieTiming;
use crate::macos_camera_run_finalizer::ClosedRun;

const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub(super) const MAX_TAKE_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_COMPACT_NS: u64 = 7 * 24 * 60 * 60 * 1_000_000_000;

/// Stage retention precedes every fallible metadata and bound check. No
/// rejected nonempty file is deleted or published by this function.
pub(super) fn prepare_closed_run(
    mut stage: MacCameraStage,
    closed: NativeClosedFile,
    capture_id: &str,
    index: u32,
    prior_bytes: u64,
) -> Result<(ClosedRun, u64)> {
    stage.retain_on_failure();
    if !record_recovery::is_plain_regular_file(stage.stage_path()).unwrap_or(false) {
        return Err(error("closed camera stage is not a plain regular file"));
    }
    let bytes = std::fs::symlink_metadata(stage.stage_path())
        .map_err(|cause| error(&format!("cannot inspect closed camera file: {cause}")))?
        .len();
    let total_bytes = prior_bytes
        .checked_add(bytes)
        .filter(|total| *total <= MAX_TAKE_BYTES)
        .ok_or_else(|| error("camera take has reached its 64 GiB file limit; stop this take"))?;
    if bytes == 0 || bytes > MAX_FILE_BYTES {
        return Err(error(
            "camera run is empty or exceeds its 16 GiB file limit",
        ));
    }
    if closed.first_compact_ns >= closed.last_compact_end_ns
        || closed.last_compact_end_ns > MAX_COMPACT_NS
    {
        return Err(error(
            "camera run exceeds the seven-day compact recording limit",
        ));
    }
    let timing = NativeMovieTiming {
        start_pts_ns: closed.first_pts_ns,
        last_pts_ns: closed.last_pts_ns,
        last_duration_ns: closed.last_duration_ns,
        last_cadence_ns: closed.last_cadence_ns,
        callback_count: closed.accepted_count,
        stop_pts_ns: closed.first_excluded_pts_ns,
        stop_cadence_ns: closed.first_excluded_cadence_ns,
        observed_last_pts_ns: closed.observed_last_pts_ns,
        stop_request_clock_ns: closed.close_request_clock_ns,
        finish_clock_ns: closed.writer_completion_clock_ns,
    };
    Ok((
        ClosedRun {
            stage,
            timing,
            first_compact_ns: closed.first_compact_ns,
            last_compact_end_ns: closed.last_compact_end_ns,
            capture_id: capture_id.to_owned(),
            index,
        },
        total_bytes,
    ))
}

fn error(cause: &str) -> RecordError {
    RecordError::new(error_codes::CAPTURE, "seal macOS camera run", cause).with_action(
        "Keep the staged camera files and stop this take; start a new take to continue recording.",
    )
}
