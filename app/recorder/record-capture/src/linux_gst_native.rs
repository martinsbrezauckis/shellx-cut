//! FFI bindings and owned lifecycle handle for `linux_gst_capture_native.c`.

use std::ffi::CStr;
use std::ptr::NonNull;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use record_core::Result;

use crate::linux_gst_state::{StateFailure, STOP_DEADLINE};

pub(super) type RegionLiveCb = unsafe extern "C" fn(*mut libc::c_void) -> libc::c_int;

#[repr(C)]
pub(super) struct SxcGstRegion {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    parent_width: u32,
    parent_height: u32,
}

impl SxcGstRegion {
    pub(super) fn from_capture_region(region: crate::CaptureRegion) -> Self {
        let (left, top, width, height, parent_width, parent_height) = region.native_parts();
        Self {
            left,
            top,
            width,
            height,
            parent_width,
            parent_height,
        }
    }
}

#[repr(C)]
pub(super) struct NativeGstRunOpaque {
    _private: [u8; 0],
}

pub(super) type FormatLocationCb = unsafe extern "C" fn(
    user_data: *mut libc::c_void,
    fragment_id: u32,
    out_path: *mut libc::c_char,
    out_cap: libc::size_t,
) -> libc::c_int;
pub(super) type PreviewCb =
    unsafe extern "C" fn(user_data: *mut libc::c_void, bytes: *const u8, len: libc::size_t);
pub(super) type FirstBufferCb = unsafe extern "C" fn(user_data: *mut libc::c_void);
pub(super) type AdmitCb = unsafe extern "C" fn(user_data: *mut libc::c_void) -> libc::c_int;
pub(super) type FragmentClosedCb = unsafe extern "C" fn(
    user_data: *mut libc::c_void,
    fragment_id: u32,
    location: *const libc::c_char,
    offset_ns: u64,
    duration_ns: u64,
);

unsafe extern "C" {
    pub(super) fn sxc_linux_gst_missing_plugin(
        require_pipewire: libc::c_int,
    ) -> *const libc::c_char;
    pub(super) fn sxc_linux_gst_start(
        pipewire_fd: libc::c_int,
        node: u32,
        test_caps: *const libc::c_char,
        test_props: *const libc::c_char,
        max_fragment_ns: u64,
        region: *const SxcGstRegion,
        source_serial: u64,
        is_live: Option<RegionLiveCb>,
        live_context: *mut libc::c_void,
        user_data: *mut libc::c_void,
        on_loc: FormatLocationCb,
        on_prev: PreviewCb,
        on_first: FirstBufferCb,
        on_admit: AdmitCb,
        reason: *mut libc::c_char,
        reason_size: u32,
        left_alive: *mut libc::c_int,
    ) -> *mut NativeGstRunOpaque;
    pub(super) fn sxc_linux_gst_play(
        run: *mut NativeGstRunOpaque,
        timeout_ms: u32,
        stop_flag: *const u8,
        reason: *mut libc::c_char,
        reason_size: u32,
    ) -> libc::c_int;
    pub(super) fn sxc_linux_gst_version(major: *mut u32, minor: *mut u32, micro: *mut u32);
    pub(super) fn sxc_linux_gst_poll(
        run: *mut NativeGstRunOpaque,
        timeout_ms: u32,
        on_closed: FragmentClosedCb,
        user_data: *mut libc::c_void,
    ) -> libc::c_int;
    pub(super) fn sxc_linux_gst_drain(
        run: *mut NativeGstRunOpaque,
        timeout_ms: u32,
        on_closed: FragmentClosedCb,
        user_data: *mut libc::c_void,
    ) -> libc::c_int;
    pub(super) fn sxc_linux_gst_schedule_next_split(
        run: *mut NativeGstRunOpaque,
        interval_ns: u64,
    ) -> libc::c_int;
    pub(super) fn sxc_linux_gst_request_keyframe(run: *mut NativeGstRunOpaque);
    pub(super) fn sxc_linux_gst_send_eos(run: *mut NativeGstRunOpaque) -> libc::c_int;
    pub(super) fn sxc_linux_gst_send_region_eos(run: *mut NativeGstRunOpaque) -> libc::c_int;
    pub(super) fn sxc_linux_gst_stop(run: *mut NativeGstRunOpaque, timeout_ms: u32) -> libc::c_int;
    pub(super) fn sxc_linux_gst_retired(run: *mut NativeGstRunOpaque) -> libc::c_int;
    pub(super) fn sxc_linux_gst_diagnosis(
        run: *mut NativeGstRunOpaque,
        out: *mut libc::c_char,
        out_size: u32,
    );
    pub(super) fn sxc_linux_gst_free(run: *mut NativeGstRunOpaque);
}

/// Owner of one native capture run. All calls come from the one blocking
/// thread that created it (the pointer is not `Send`), which is the rule every
/// `unsafe` call in this module and in `linux_gst_capture` relies on: the C side
/// takes no lock around the run's own fields except where it says so.
///
/// When a bounded state change gives up, the native helper thread owns the
/// pipeline and `stranded` is set: nothing may call into the run again, and
/// `Drop` does nothing (the helper frees the run when its call returns).
pub(super) struct NativeGstRun {
    pub(super) pointer: NonNull<NativeGstRunOpaque>,
    pub(super) stranded: bool,
    pub(super) stop_attempted: bool,
}

impl NativeGstRun {
    pub(super) fn ptr(&self) -> *mut NativeGstRunOpaque {
        self.pointer.as_ptr()
    }

    pub(super) fn is_stranded(&self) -> bool {
        self.stranded
    }

    /// Start the pipeline, waiting at most `deadline` and giving up early when
    /// `stop` is raised.
    pub(super) fn play(
        &mut self,
        deadline: Duration,
        stop: &AtomicBool,
    ) -> std::result::Result<(), StateFailure> {
        let mut reason = [0 as libc::c_char; 512];
        let rc = unsafe {
            sxc_linux_gst_play(
                self.ptr(),
                millis(deadline),
                stop.as_ptr().cast::<u8>().cast_const(),
                reason.as_mut_ptr(),
                reason.len() as u32,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let reason = unsafe { CStr::from_ptr(reason.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let failure = StateFailure::from_code(rc, deadline, reason);
        self.stranded = failure.is_stranded();
        Err(failure)
    }

    /// Take the pipeline to NULL, waiting at most `deadline`.
    pub(super) fn stop_pipeline(&mut self, deadline: Duration) -> Result<()> {
        if self.stranded {
            return Err(StateFailure::Cancelled.into_stop_error());
        }
        self.stop_attempted = true;
        let rc = unsafe { sxc_linux_gst_stop(self.ptr(), millis(deadline)) };
        if rc == 0 && unsafe { sxc_linux_gst_retired(self.ptr()) } != 0 {
            return Ok(());
        }
        let reason = if rc == -2 {
            String::new()
        } else {
            self.diagnosis()
        };
        let failure = StateFailure::from_code(if rc == 0 { -1 } else { rc }, deadline, reason);
        self.stranded = failure.is_stranded();
        Err(failure.into_stop_error())
    }

    pub(super) fn diagnosis(&self) -> String {
        if self.stranded {
            return String::new();
        }
        let mut out = [0 as libc::c_char; 512];
        // SAFETY: the pointer is the live run owned by this handle (never freed
        // before `Drop`, never touched once stranded); the C side copies the
        // text into `out` under its lock and NUL-terminates it within `out.len()`.
        unsafe { sxc_linux_gst_diagnosis(self.ptr(), out.as_mut_ptr(), out.len() as u32) };
        unsafe { CStr::from_ptr(out.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }
}

fn millis(deadline: Duration) -> u32 {
    u32::try_from(deadline.as_millis()).unwrap_or(u32::MAX)
}

impl Drop for NativeGstRun {
    fn drop(&mut self) {
        if self.stranded {
            return;
        }
        if !self.stop_attempted && unsafe { sxc_linux_gst_retired(self.ptr()) } == 0 {
            // Not stopped by the capture loop (an early return): bounded too.
            let rc = unsafe { sxc_linux_gst_stop(self.ptr(), millis(STOP_DEADLINE)) };
            if rc == -2 {
                self.stranded = true;
                return;
            }
        }
        if unsafe { sxc_linux_gst_retired(self.ptr()) } != 0 {
            unsafe { sxc_linux_gst_free(self.ptr()) };
        }
    }
}

// Test hooks of the native file: a delay injected into the state-change
// thread, and how many stranded pipelines were released late.
#[cfg(test)]
unsafe extern "C" {
    pub(super) fn sxc_linux_gst_test_set_state_delay(to_null: libc::c_int, ms: u32);
    pub(super) fn sxc_linux_gst_test_stranded_released() -> libc::c_int;
    pub(super) fn sxc_linux_gst_test_closed_message(
        variant: libc::c_int,
        id: *mut u32,
        offset: *mut u64,
        duration: *mut u64,
        why: *mut libc::c_char,
        why_cap: libc::size_t,
    ) -> libc::c_int;
    pub(super) fn sxc_linux_gst_test_set_source_arg(
        name: *const libc::c_char,
        value: *const libc::c_char,
    ) -> libc::c_int;
    pub(super) fn sxc_linux_gst_test_post_error(text: *const libc::c_char) -> libc::c_int;
    pub(super) fn sxc_linux_gst_test_resize(width: libc::c_int, height: libc::c_int)
        -> libc::c_int;
    pub(super) fn sxc_linux_gst_test_missing_property(
        why: *mut libc::c_char,
        why_cap: libc::size_t,
    ) -> libc::c_int;
}
