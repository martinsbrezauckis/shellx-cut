//! Owned macOS process-tap lifetime and measured packet-clock facts.

use crate::macos_system_audio_spool::TapGaps;
use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

#[path = "macos_system_tap_maintenance.rs"]
mod maintenance;
use maintenance::TapMaintenance;
use std::time::{Duration, Instant};

mod placement;
use placement::TapGate;

type PauseRead =
    unsafe extern "C" fn(*const c_void, u64, usize, u32, u64, *mut u64, *mut usize) -> usize;

const TEARDOWN_FAILED: i32 = -5; // Shared with mac_systemaudio.mm.

extern "C" {
    fn sxc_sysaudio_start_gated(
        pause_read: Option<PauseRead>,
        pause_end: Option<unsafe extern "C" fn(*const std::ffi::c_void)>,
        pause_context: *const std::ffi::c_void,
        retirement_failed: *mut bool,
    ) -> *mut std::ffi::c_void;
    fn sxc_sysaudio_retire(ctx: *mut c_void) -> i32;
    fn sxc_sysaudio_reopen(ctx: *mut c_void) -> i32;
    fn AudioGetCurrentHostTime() -> u64;
    fn AudioConvertHostTimeToNanos(host_time: u64) -> u64;
    fn sxc_sysaudio_stop(
        ctx: *mut std::ffi::c_void,
        out_samples: *mut *mut f32,
        out_count: *mut u64,
        out_channels: *mut u32,
        out_rate: *mut f64,
        out_first_packet_ms: *mut u64,
    ) -> i32;
    fn sxc_sysaudio_copy_new(
        ctx: *mut std::ffi::c_void,
        out_samples: *mut *mut f32,
        out_count: *mut u64,
        out_channels: *mut u32,
        out_rate: *mut f64,
        out_first_packet_ms: *mut u64,
    ) -> i32;
    fn sxc_sysaudio_free(p: *mut f32);
}

/// Samples that arrived since the previous [`SystemAudioTap::copy_new`].
pub(crate) struct NewSystemAudio {
    pub(crate) samples: Option<SystemAudioBuffer>,
    pub(crate) channels: u32,
    pub(crate) rate: f64,
    /// Capture-clock offset of the first packet, once one arrived.
    pub(crate) first_packet_offset_ms: Option<u64>,
    pub(crate) gaps: Option<TapGaps>,
}

pub(crate) struct SystemAudioTap {
    ctx: Option<NonNull<std::ffi::c_void>>,
    clock_offset_ms: u64,
    // Stable callback address, released only after confirmed retirement.
    pause_gate: Option<Box<TapGate>>,
    copied_frames: Cell<u64>,
    maintenance: Option<TapMaintenance>,
}

impl SystemAudioTap {
    pub(crate) fn start(clock_offset_ms: u64) -> Option<Self> {
        Self::start_native(clock_offset_ms, None)
    }

    pub(crate) fn start_with_pause_gate(
        origin: Instant,
        gate: Option<crate::PauseGate>,
    ) -> Option<Self> {
        match gate {
            Some(gate) => Self::start_native(
                0,
                Some(Box::new(TapGate::new(gate, origin, Arc::default()))),
            ),
            None => Self::start(u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX)),
        }
    }

    fn start_native(clock_offset_ms: u64, pause_gate: Option<Box<TapGate>>) -> Option<Self> {
        let (reader, context) = match pause_gate.as_deref() {
            Some(gate) => (
                Some(pause_read as PauseRead),
                std::ptr::from_ref(gate).cast(),
            ),
            None => (None, std::ptr::null()),
        };
        let mut retirement_failed = false;
        let ctx = unsafe {
            sxc_sysaudio_start_gated(
                reader,
                reader.map(|_| pause_end as unsafe extern "C" fn(_)),
                context,
                &mut retirement_failed,
            )
        };
        if retirement_failed {
            // The failed start left a native context that still borrows this Box.
            std::mem::forget(pause_gate);
            return None;
        }
        let ctx = NonNull::new(ctx)?;
        let maintenance = pause_gate.as_ref().and_then(|tap_gate| {
            TapMaintenance::start(ctx, tap_gate.gate.clone(), tap_gate.source.clone())
        });
        let mut tap = Self {
            ctx: Some(ctx),
            clock_offset_ms,
            pause_gate,
            copied_frames: Cell::new(0),
            maintenance,
        };
        if tap.pause_gate.is_some() && tap.maintenance.is_none() {
            tap.stop_unpublished();
            return None;
        }
        Some(tap)
    }

    pub(crate) fn finish(mut self) -> SystemAudioResult {
        self.finish_maintenance();
        let ctx = self.ctx.take().expect("system audio context is present");
        let mut out_ptr = std::ptr::null_mut();
        let mut count = 0;
        let mut channels = 0;
        let mut rate = 0.0;
        let mut first_packet_after_tap_ms = u64::MAX;
        let rc = unsafe {
            sxc_sysaudio_stop(
                ctx.as_ptr(),
                &mut out_ptr,
                &mut count,
                &mut channels,
                &mut rate,
                &mut first_packet_after_tap_ms,
            )
        };
        let gaps = self.pause_gate.as_deref().map(TapGate::take_gaps);
        self.retain_gate_if_needed(rc);
        let preserved_prefix = rc == TEARDOWN_FAILED && !out_ptr.is_null() && count != 0;
        let samples = if rc == 0 || preserved_prefix {
            unsafe { SystemAudioBuffer::from_ffi(out_ptr, count) }
        } else {
            if !out_ptr.is_null() {
                unsafe { sxc_sysaudio_free(out_ptr) };
            }
            None
        };
        let rc = if preserved_prefix && samples.is_some() {
            0
        } else {
            rc
        };
        SystemAudioResult {
            rc,
            samples,
            count,
            channels,
            rate,
            gaps,
            first_packet_offset_ms: (first_packet_after_tap_ms != u64::MAX).then(|| {
                self.clock_offset_ms
                    .saturating_add(first_packet_after_tap_ms)
            }),
        }
    }

    /// Copy what arrived since the last call while the tap keeps running. The
    /// whole take is still handed over by [`Self::finish`] at Stop; this copy
    /// only feeds the crash-safe `.system-wav-*.part` file.
    pub(crate) fn copy_new(&self) -> Option<NewSystemAudio> {
        let ctx = self.ctx?;
        let mut out_ptr = std::ptr::null_mut();
        let (mut count, mut channels, mut rate) = (0, 0, 0.0);
        let mut first_packet_after_tap_ms = u64::MAX;
        let rc = unsafe {
            sxc_sysaudio_copy_new(
                ctx.as_ptr(),
                &mut out_ptr,
                &mut count,
                &mut channels,
                &mut rate,
                &mut first_packet_after_tap_ms,
            )
        };
        if rc != 0 {
            if !out_ptr.is_null() {
                unsafe { sxc_sysaudio_free(out_ptr) };
            }
            return None;
        }
        let first = self.copied_frames.get();
        let end = first + count / u64::from(channels.max(1));
        self.copied_frames.set(end);
        let gaps = self
            .pause_gate
            .as_ref()
            .map(|gate| gate.copy_gaps(first, end));
        Some(NewSystemAudio {
            gaps,
            samples: unsafe { SystemAudioBuffer::from_ffi(out_ptr, count) },
            channels,
            rate,
            first_packet_offset_ms: (first_packet_after_tap_ms != u64::MAX).then(|| {
                self.clock_offset_ms
                    .saturating_add(first_packet_after_tap_ms)
            }),
        })
    }

    /// Explicit terminal teardown for a tap whose samples must not be
    /// published. The FFI stop call is synchronous; `Drop` retains the same
    /// fallback only for callers that cannot reach their owned shutdown path.
    pub(crate) fn abort(mut self) {
        self.stop_unpublished();
    }

    fn stop_unpublished(&mut self) {
        self.finish_maintenance();
        let Some(ctx) = self.ctx.take() else { return };
        let rc = unsafe {
            sxc_sysaudio_stop(
                ctx.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        self.retain_gate_if_needed(rc);
    }
}

impl Drop for SystemAudioTap {
    fn drop(&mut self) {
        self.stop_unpublished();
    }
}

pub(crate) struct SystemAudioBuffer {
    ptr: NonNull<f32>,
    len: usize,
}

impl SystemAudioBuffer {
    unsafe fn from_ffi(ptr: *mut f32, count: u64) -> Option<Self> {
        let ptr = NonNull::new(ptr)?;
        let len = match usize::try_from(count) {
            Ok(len) if len > 0 && len <= (isize::MAX as usize) / std::mem::size_of::<f32>() => len,
            _ => {
                unsafe { sxc_sysaudio_free(ptr.as_ptr()) };
                return None;
            }
        };
        Some(Self { ptr, len })
    }

    pub(crate) fn as_slice(&self) -> &[f32] {
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for SystemAudioBuffer {
    fn drop(&mut self) {
        unsafe { sxc_sysaudio_free(self.ptr.as_ptr()) };
    }
}

pub(crate) struct SystemAudioResult {
    pub(crate) rc: i32,
    pub(crate) samples: Option<SystemAudioBuffer>,
    pub(crate) count: u64,
    pub(crate) channels: u32,
    pub(crate) rate: f64,
    pub(crate) first_packet_offset_ms: Option<u64>,
    pub(crate) gaps: Option<TapGaps>,
}

// Pair admission with the native EndPacket guard. The tap owner retains this
// context until the native callback is retired.
unsafe extern "C" fn pause_read(
    context: *const c_void,
    captured_ns: u64,
    frames: usize,
    rate: u32,
    next_frame: u64,
    first_offset_ms: *mut u64,
    gap: *mut usize,
) -> usize {
    let Some(context) = (unsafe { context.cast::<TapGate>().as_ref() }) else {
        return frames;
    };
    let received_at = Instant::now();
    let paused = context
        .gate
        .begin_audio_packet_raw(crate::RecordingStream::SystemAudio);
    let before = Instant::now();
    let now = unsafe { AudioConvertHostTimeToNanos(AudioGetCurrentHostTime()) };
    let captured_at = now
        .checked_sub(captured_ns)
        .filter(|_| captured_ns != 0)
        .and_then(|age| before.checked_sub(Duration::from_nanos(age)));
    context.source.observe_capture_time(captured_at);
    if paused {
        return frames;
    }
    let Some((first_offset_ms, gap)) = (unsafe { first_offset_ms.as_mut().zip(gap.as_mut()) })
    else {
        return frames;
    };
    let Some((skip, silence)) = context.place_packet(
        received_at,
        captured_at,
        frames,
        rate,
        next_frame,
        first_offset_ms,
    ) else {
        return frames;
    };
    *gap = silence;
    skip
}

unsafe extern "C" fn pause_end(context: *const c_void) {
    if let Some(context) = unsafe { context.cast::<TapGate>().as_ref() } {
        context
            .gate
            .end_audio_packet_raw(crate::RecordingStream::SystemAudio);
    }
}
