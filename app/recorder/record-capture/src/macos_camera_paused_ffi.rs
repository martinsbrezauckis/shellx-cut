//! Exact ABI and checked stage helpers for the gated AVFoundation writer.

use crate::macos_camera_admission::NativeAdmission;
use crate::macos_camera_finalization::MacCameraStage;
use record_core::{error_codes, RecordError, Result};
use std::ffi::{c_char, c_void, CStr, CString};

pub(super) const ERROR_CAPACITY: usize = 1024;

pub(super) fn stage_reservation_error(cause: RecordError) -> RecordError {
    cause.with_action("Keep the existing camera files and stop this take; start a new take to continue recording.")
}

#[repr(C)]
#[derive(Default)]
pub(super) struct NativeClosedFile {
    pub(super) first_pts_ns: u64,
    pub(super) last_pts_ns: u64,
    pub(super) last_duration_ns: u64,
    pub(super) last_cadence_ns: u64,
    pub(super) accepted_count: u64,
    pub(super) first_excluded_pts_ns: u64,
    pub(super) first_excluded_cadence_ns: u64,
    pub(super) observed_last_pts_ns: u64,
    pub(super) close_request_clock_ns: u64,
    pub(super) writer_completion_clock_ns: u64,
    pub(super) first_compact_ns: u64,
    pub(super) last_compact_end_ns: u64,
}

pub(super) fn empty_prepared_stage(stage: &MacCameraStage) -> Result<bool> {
    match std::fs::symlink_metadata(stage.stage_path()) {
        Err(cause) if cause.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(cause) => Err(error("inspect empty camera run", &cause.to_string())),
        Ok(meta) => Ok(meta.file_type().is_file() && meta.len() == 0),
    }
}

pub(super) fn stage_path(stage: &MacCameraStage) -> Result<CString> {
    use std::os::unix::ffi::OsStrExt;
    cstring(
        stage.stage_path().as_os_str().as_bytes(),
        "camera stage path",
    )
}

pub(super) fn cstring(bytes: &[u8], name: &str) -> Result<CString> {
    CString::new(bytes).map_err(|_| {
        error(
            "prepare macOS camera",
            &format!("{name} contains a NUL byte"),
        )
    })
}

pub(super) fn native_error(action: &str, bytes: &[c_char; ERROR_CAPACITY]) -> RecordError {
    let detail = unsafe { CStr::from_ptr(bytes.as_ptr()) }.to_string_lossy();
    error(
        action,
        if detail.is_empty() {
            "AVFoundation camera operation failed"
        } else {
            &detail
        },
    )
}

pub(super) fn limit_error() -> RecordError {
    RecordError::new(
        error_codes::CAPTURE,
        "resume macOS camera",
        "This camera recording has reached its limit of 16 runs.",
    )
    .with_action("Stop this take and start another to keep recording the camera.")
}

pub(super) fn error(message: &str, cause: &str) -> RecordError {
    RecordError::new(error_codes::CAPTURE, message, cause).with_action(
        "Keep the original camera files and recover this take, then retry with a new recording.",
    )
}

unsafe extern "C" {
    pub(super) fn sxc_macos_camera_paused_start(
        device_uid: *const c_char,
        stage_path: *const c_char,
        admit: unsafe extern "C" fn(
            *mut c_void,
            u64,
            *mut c_void,
            u64,
            *mut NativeAdmission,
        ) -> i32,
        accepted: unsafe extern "C" fn(*mut c_void, u64, u64, *mut c_char, usize) -> i32,
        context: *mut c_void,
        error: *mut c_char,
        capacity: usize,
    ) -> *mut c_void;
    pub(super) fn sxc_macos_camera_paused_clock_now(
        handle: *mut c_void,
        error: *mut c_char,
        capacity: usize,
    ) -> u64;
    pub(super) fn sxc_macos_camera_pause_file(
        handle: *mut c_void,
        close_clock_ns: u64,
        closed: *mut NativeClosedFile,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    pub(super) fn sxc_macos_camera_resume_file(
        handle: *mut c_void,
        stage_path: *const c_char,
        generation: u64,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    pub(super) fn sxc_macos_camera_paused_shutdown(
        handle: *mut c_void,
        closed: *mut NativeClosedFile,
        device_lost: *mut i32,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    pub(super) fn sxc_macos_camera_paused_abort(
        handle: *mut c_void,
        writer_settled: *mut i32,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
}
