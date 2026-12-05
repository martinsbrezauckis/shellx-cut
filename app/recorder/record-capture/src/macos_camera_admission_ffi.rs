//! AVFoundation callback ABI for accepted camera frame timing.

use super::*;

/// Native callback ABI, run on the camera's SERIAL sample queue. `out` is
/// initialized on every call. Return codes: -1 invalid clock/owner; 0 reject;
/// 1 accept; 2 reject an interval crossing the exact close edge;
/// 3 reject a sample captured at/after close; 4 hold for actual frame end.
/// Codes 2/3/5 are chronology witnesses, not PauseSealed acknowledgements.
/// Code 5 means this run closed before any open epoch was observed. The writer
/// must still finish or prove empty. No code admits a partial frame interval.
#[repr(C)]
pub(crate) struct NativeAdmission {
    pub(crate) compact_ns: u64,
    pub(crate) overhang_ns: u64,
}

/// # Safety
/// `context` must point to a live `Box<CameraAdmission>` and `out` to writable
/// native storage. Detach and drain every native callback queue before freeing
/// the Box; a timeout must retain the allocation until terminal teardown.
pub(crate) unsafe extern "C" fn admit_camera_sample(
    context: *mut c_void,
    sample_pts_ns: u64,
    session_clock: *mut c_void,
    duration_ns: u64,
    out: *mut NativeAdmission,
) -> i32 {
    let Some(out) = (unsafe { out.as_mut() }) else {
        return -1;
    };
    *out = NativeAdmission {
        compact_ns: 0,
        overhang_ns: 0,
    };
    let Some(context) = (unsafe { (context as *const CameraAdmission).as_ref() }) else {
        return -1;
    };
    let before_clock = Instant::now();
    let session_clock_now_ns = unsafe { sxc_macos_camera_sample_clock(session_clock) };
    let after_clock = Instant::now();
    match context.decide(
        sample_pts_ns,
        session_clock_now_ns,
        before_clock,
        after_clock,
        duration_ns,
    ) {
        Verdict::InvalidClock => -1,
        Verdict::Reject => 0,
        Verdict::AfterClosedEdge => 3,
        Verdict::CrossesClosedEdge { overhang_ns } => {
            out.overhang_ns = overhang_ns;
            2
        }
        Verdict::FrameEndPending => 4,
        Verdict::ClosedWithoutEpoch => 5,
        Verdict::Accept { compact_ns } => {
            out.compact_ns = compact_ns;
            1
        }
    }
}

/// Called only after AVAssetWriterInput accepted the exact sample. A native
/// append failure never opens P1 or retires the screen/input streams.
pub(crate) unsafe extern "C" fn accepted_camera_sample(
    context: *mut c_void,
    sample_pts_ns: u64,
    compact_ns: u64,
    reason: *mut c_char,
    reason_capacity: usize,
) -> i32 {
    let Some(context) = (unsafe { (context as *const CameraAdmission).as_ref() }) else {
        write_reason(
            reason,
            reason_capacity,
            "camera admission context is unavailable",
        );
        return -1;
    };
    match std::panic::catch_unwind(|| context.accepted_native_sample(sample_pts_ns, compact_ns)) {
        Ok(Ok(())) => 0,
        Ok(Err(cause)) => {
            write_reason(reason, reason_capacity, &cause);
            -1
        }
        Err(_) => {
            write_reason(reason, reason_capacity, "camera native callback panicked");
            -1
        }
    }
}

fn write_reason(out: *mut c_char, capacity: usize, message: &str) {
    if out.is_null() || capacity == 0 {
        return;
    }
    let mut length = message.len().min(capacity - 1);
    while !message.is_char_boundary(length) {
        length -= 1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(message.as_ptr(), out.cast::<u8>(), length);
        *out.add(length) = 0;
    }
}

unsafe extern "C" {
    fn sxc_macos_camera_sample_clock(clock: *mut c_void) -> u64;
}
