//! Shared-gate mapping and owner-thread boundary acknowledgements.

use std::time::{Duration, Instant};

use crate::{
    PauseGate, RecordingStream, StreamAcknowledgement, StreamBoundary, StreamBoundaryKind,
};
use record_core::Result;

use super::error;
use super::native::{sxc_linux_camera_boundary, NativeRun};
use super::timing::monotonic_instant;

/// Immutable callback storage. Native Stop retires callbacks before dropping it;
/// a failed shutdown retains the allocation with the live native writer.
pub(super) struct PauseContext {
    gate: PauseGate,
    origin: Instant,
    anchor: Instant,
    mono_ns: u64,
}

impl PauseContext {
    pub(super) fn new(gate: PauseGate, origin: Instant) -> Result<Box<Self>> {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
            return Err(error(
                "start Linux camera",
                "monotonic clock is unavailable",
            ));
        }
        let mono_ns = u64::try_from(ts.tv_sec)
            .ok()
            .and_then(|s| s.checked_mul(1_000_000_000))
            .and_then(|s| s.checked_add(u64::try_from(ts.tv_nsec).ok()?))
            .ok_or_else(|| error("start Linux camera", "monotonic clock overflow"))?;
        Ok(Box::new(Self {
            gate,
            origin,
            anchor: monotonic_instant(mono_ns)?,
            mono_ns,
        }))
    }

    fn instant(&self, mono: u64) -> Option<Instant> {
        if mono >= self.mono_ns {
            self.anchor
                .checked_add(Duration::from_nanos(mono - self.mono_ns))
        } else {
            self.anchor
                .checked_sub(Duration::from_nanos(self.mono_ns - mono))
        }
    }

    pub(super) fn monotonic(&self, at: Instant) -> Option<u64> {
        if at >= self.anchor {
            self.mono_ns
                .checked_add(u64::try_from(at.duration_since(self.anchor).as_nanos()).ok()?)
        } else {
            self.mono_ns
                .checked_sub(u64::try_from(self.anchor.duration_since(at).as_nanos()).ok()?)
        }
    }

    fn shift(&self, mono: u64) -> Option<Option<u64>> {
        let at = self.instant(mono)?;
        let Some(compact) = self.gate.compact_duration(at) else {
            return Some(None);
        };
        let raw = at.checked_duration_since(self.origin)?;
        // Use the same P1 snapshot at nanosecond precision. A completed
        // pause has one constant shift, including fractional milliseconds.
        // No-pause identity is exactly zero: no writable copy or mutation.
        Some(Some(
            u64::try_from(raw.checked_sub(compact)?.as_nanos()).ok()?,
        ))
    }
}

pub(super) unsafe extern "C" fn map_frame(
    user: *mut libc::c_void,
    mono: u64,
    shift: *mut u64,
) -> libc::c_int {
    if user.is_null() || shift.is_null() {
        return -1;
    }
    match std::panic::catch_unwind(|| unsafe { map_first_frame(user, mono, shift) }) {
        Ok(2) => return 2,
        Ok(0) => {}
        _ => return -1,
    }
    // Never unwind through the native probe. Poison/overflow/panic fails closed.
    match std::panic::catch_unwind(|| unsafe { &*user.cast::<PauseContext>() }.shift(mono)) {
        Ok(Some(Some(value))) => {
            unsafe { *shift = value };
            1
        }
        Ok(Some(None)) => 0,
        _ => -1,
    }
}

/// A provisional raw frame may enter x264 while P1 stays closed. Only the
/// corresponding parsed encoded access unit may publish the camera-only cut.
pub(super) unsafe extern "C" fn map_first_frame(
    user: *mut libc::c_void,
    mono: u64,
    shift: *mut u64,
) -> libc::c_int {
    if user.is_null() || shift.is_null() {
        return -1;
    }
    let context = unsafe { &*user.cast::<PauseContext>() };
    let Some(at) = context.instant(mono) else {
        return -1;
    };
    if context.gate.camera_only_activation_generation().is_none() {
        return 0;
    }
    let Some(compact) = context.gate.provisional_camera_only_compact_duration(at) else {
        // A queued pre-probe frame is stale, not a damaged native clock.
        // The ordinary closed-gate branch below drops it without poisoning
        // the selected device for a later fresh frame.
        return 0;
    };
    let Some(value) = at
        .checked_duration_since(context.origin)
        .and_then(|raw| raw.checked_sub(compact))
        .and_then(|shift| u64::try_from(shift.as_nanos()).ok())
    else {
        return -1;
    };
    unsafe { *shift = value };
    2
}

pub(super) unsafe extern "C" fn accepted_encoded_frame(
    user: *mut libc::c_void,
    mono: u64,
) -> libc::c_int {
    std::panic::catch_unwind(|| unsafe { accepted_encoded_frame_inner(user, mono) }).unwrap_or(-1)
}

unsafe fn accepted_encoded_frame_inner(user: *mut libc::c_void, mono: u64) -> libc::c_int {
    if user.is_null() {
        return -1;
    }
    let context = unsafe { &*user.cast::<PauseContext>() };
    let Some(at) = context.instant(mono) else {
        return -1;
    };
    let Some(generation) = context.gate.camera_only_activation_generation() else {
        return -1;
    };
    match context.gate.note_camera_only_picture(generation, at) {
        Ok(()) => 0,
        Err(_) => -1,
    }
}

impl NativeRun {
    pub(super) fn request_boundary(
        &mut self,
        boundary: &StreamBoundary,
        at: Instant,
    ) -> Result<StreamAcknowledgement> {
        let context = self.pause_context.as_ref().ok_or_else(|| {
            error(
                "pause Linux camera",
                "the shared pause gate is not installed",
            )
        })?;
        if !context.gate.is_paused()
            || !boundary.streams().contains(&RecordingStream::CameraVideo)
            || boundary.generation <= self.pause_generation
        {
            return Err(error(
                "pause Linux camera",
                "camera boundary is stale or the shared gate is open",
            ));
        }
        let pause = boundary.kind == StreamBoundaryKind::Pause;
        // A prepared Resume can be cancelled by a different stream while P1
        // stays closed. A later Resume generation may reuse this open device;
        // native readiness still requires its preserved pause anchor.
        if pause && self.pause_requested {
            return Err(error(
                "pause Linux camera",
                "camera boundary is out of order",
            ));
        }
        let mono = context
            .monotonic(at)
            .ok_or_else(|| error("pause Linux camera", "camera boundary timestamp overflow"))?;
        let ready = unsafe { sxc_linux_camera_boundary(self.ptr(), mono, i32::from(pause)) } == 0;
        if !ready && pause {
            return Err(error(
                "pause Linux camera",
                "the native camera writer could not seal",
            ));
        }
        if !ready {
            let diagnosis = self.diagnosis();
            return Err(error("resume Linux camera", &diagnosis));
        }
        self.pause_generation = boundary.generation;
        if ready {
            self.pause_requested = pause;
        }
        Ok(match (pause, ready) {
            (true, _) => StreamAcknowledgement::PauseSealed {
                stream: RecordingStream::CameraVideo,
                generation: boundary.generation,
            },
            (false, true) => StreamAcknowledgement::ResumeReady {
                stream: RecordingStream::CameraVideo,
                generation: boundary.generation,
            },
            (false, false) => StreamAcknowledgement::ResumeRefused {
                stream: RecordingStream::CameraVideo,
                generation: boundary.generation,
            },
        })
    }
}
