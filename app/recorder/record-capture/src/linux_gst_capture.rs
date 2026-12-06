//! Continuous GStreamer capture with closed fragments and memory-only preview.
//!
//! One GStreamer pipeline consumes the portal PipeWire stream for the entire
//! recording without reopening the remote across 15-second checkpoints.
//! `splitmuxsink` closes each fragment independently and posts its offset and
//! duration on the bus, allowing background verification and journal publication
//! while the next fragment is already recording.

use std::ffi::CStr;
#[cfg(test)]
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use record_core::{RecordError, Result};

use crate::active_capture_preview::{ActiveCapturePreview, NativePreviewPixels};
use crate::checkpoint::Checkpoints;
use crate::linux_gst_native::SxcGstRegion;
use crate::linux_gst_native::{
    sxc_linux_gst_drain, sxc_linux_gst_missing_plugin, sxc_linux_gst_poll,
    sxc_linux_gst_request_keyframe, sxc_linux_gst_retired, sxc_linux_gst_schedule_next_split,
    sxc_linux_gst_send_eos, sxc_linux_gst_send_region_eos, sxc_linux_gst_start,
    sxc_linux_gst_version, NativeGstRun,
};
use crate::linux_gst_publisher::{
    BackgroundGstPublisher, ClosedFragment, FragmentOrderer, GstStageReserver, PUBLISH_FINISH_WAIT,
};
use crate::linux_gst_state::StateDeadlines;
use crate::linux_runtime::cap_err;
use crate::source_preview_bitmap::SourcePreviewPixelFormat;
use crate::{CaptureReadiness, CaptureRegion, LinuxRegionValidity};

pub(crate) const PREVIEW_WIDTH: usize = 320;
pub(crate) const PREVIEW_HEIGHT: usize = 180;
pub(crate) const PREVIEW_STRIDE: usize = PREVIEW_WIDTH * 4;
pub(crate) const PREVIEW_FRAME_BYTES: usize = PREVIEW_STRIDE * PREVIEW_HEIGHT;
#[cfg(test)]
pub(crate) const REQUIRED_ELEMENTS: [&str; 3] = ["x264enc", "mp4mux", "splitmuxsink"];

const POLL_TIMEOUT_MS: u32 = 20;
const EOS_DRAIN_TIMEOUT: Duration = Duration::from_secs(15);
const PRE_FIRST_FRAME_EOS_TIMEOUT: Duration = Duration::from_millis(500);
/// After an error the pipeline gets this long to close the open fragment, so
/// its last seconds are not lost with the error.
const ERROR_EOS_TIMEOUT: Duration = Duration::from_secs(3);
/// After an error the checkpoint worker gets this long to publish what is queued.
const SALVAGE_WAIT: Duration = Duration::from_secs(20);

/// What a finished continuous capture hands back.
pub(crate) struct CaptureOutcome {
    /// The take's true end on the capture clock.
    pub(crate) ended_ms: u64,
    pub(crate) checkpoints: Option<Checkpoints>,
    /// Sentences for the person about how the take ended, already written to
    /// the take's notes (see `capture_notes`); empty for a take that ended
    /// because Stop was pressed.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) notes: Vec<String>,
}

pub(crate) enum GstSource {
    Portal {
        portal_remote: OwnedFd,
        node: u32,
        source_serial: Option<u64>,
    },
    #[cfg(test)]
    Synthetic {
        caps: String,
        /// `name=value,name=value` set on the synthetic source (test rigs).
        props: String,
    },
    #[cfg(test)]
    SyntheticRegion {
        caps: String,
        props: String,
        source_serial: u64,
    },
}

pub(crate) struct GstContinuousCapture<'a> {
    pub source: GstSource,
    pub raw_path: &'a str,
    pub out_dir: &'a str,
    pub duration_ms: u64,
    pub start: Instant,
    pub stop: Arc<AtomicBool>,
    pub clock: crate::CaptureClock,
    pub checkpoints: Option<Checkpoints>,
    pub readiness: Option<CaptureReadiness>,
    pub active_preview: Option<ActiveCapturePreview>,
    pub region: Option<CaptureRegion>,
    pub region_validity: Option<LinuxRegionValidity>,
    pub deadlines: StateDeadlines,
}

struct CallbackContext {
    start: Instant,
    readiness: Option<CaptureReadiness>,
    active_preview: Option<(ActiveCapturePreview, u64)>,
    stage_reserver: GstStageReserver,
    first_buffer_ms: Arc<AtomicU64>,
    first_buffer_seen: Arc<AtomicBool>,
    region_validity: Option<LinuxRegionValidity>,
    stop: Arc<AtomicBool>,
    gate: Option<crate::PauseGate>,
}

struct PollContext<'a> {
    orderer: FragmentOrderer,
    eos_drain: bool,
    drained_fragments: Vec<ClosedFragment>,
    /// Every fragment id GStreamer reported closed, published or not.
    closed_ids: Vec<u32>,
    publisher: &'a BackgroundGstPublisher,
    publish_error: Option<RecordError>,
}

unsafe extern "C" fn format_location_trampoline(
    user_data: *mut libc::c_void,
    fragment_id: u32,
    out_path: *mut libc::c_char,
    out_cap: libc::size_t,
) -> libc::c_int {
    if user_data.is_null() || out_path.is_null() || out_cap == 0 {
        return -1;
    }
    let ctx = &*(user_data as *const CallbackContext);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let path = ctx.stage_reserver.reserve_fragment_path(fragment_id).ok()?;
        let bytes = path.to_str()?.as_bytes();
        if bytes.len() + 1 > out_cap {
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), out_path as *mut u8, bytes.len());
        *out_path.add(bytes.len()) = 0;
        Some(())
    }));
    match result {
        Ok(Some(())) => 0,
        _ => -1,
    }
}

unsafe extern "C" fn preview_trampoline(
    user_data: *mut libc::c_void,
    bytes: *const u8,
    len: libc::size_t,
) {
    if user_data.is_null() || bytes.is_null() {
        return;
    }
    let ctx = &*(user_data as *const CallbackContext);
    let slice = std::slice::from_raw_parts(bytes, len);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        admit_preview_frame(
            slice,
            ctx.start,
            ctx.readiness.as_ref(),
            ctx.active_preview.as_ref(),
        );
    }));
}

unsafe extern "C" fn region_live_trampoline(user_data: *mut libc::c_void) -> libc::c_int {
    if user_data.is_null() {
        return 0;
    }
    let ctx = &*(user_data as *const CallbackContext);
    libc::c_int::from(
        ctx.region_validity
            .as_ref()
            .is_some_and(LinuxRegionValidity::is_live),
    )
}

/// This route has no Pause. A picture is refused once the take is stopping:
/// the gate closes on the press, ahead of the stop flag.
unsafe extern "C" fn admit_trampoline(user_data: *mut libc::c_void) -> libc::c_int {
    if user_data.is_null() {
        return 0;
    }
    let ctx = &*(user_data as *const CallbackContext);
    let stopping = ctx.stop.load(Ordering::Acquire)
        || ctx.gate.as_ref().is_some_and(crate::PauseGate::is_terminal);
    libc::c_int::from(!stopping)
}

unsafe extern "C" fn first_buffer_trampoline(user_data: *mut libc::c_void) {
    if user_data.is_null() {
        return;
    }
    let ctx = &*(user_data as *const CallbackContext);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let ms = u64::try_from(ctx.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        ctx.first_buffer_ms.store(ms, Ordering::Release);
        ctx.first_buffer_seen.store(true, Ordering::Release);
    }));
}

unsafe extern "C" fn fragment_closed_trampoline(
    user_data: *mut libc::c_void,
    fragment_id: u32,
    _location: *const libc::c_char,
    offset_ns: u64,
    duration_ns: u64,
) {
    if user_data.is_null() {
        return;
    }
    let poll = &mut *(user_data as *mut PollContext<'_>);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        poll.closed_ids.push(fragment_id);
        // The native side reports u64::MAX when GStreamer gave no end time; the
        // timing then takes the next fragment's start, or the stop clock for
        // the last fragment.
        let duration_ns = if duration_ns == u64::MAX {
            0
        } else {
            duration_ns
        };
        let closed = ClosedFragment {
            fragment_id,
            offset_ns,
            duration_ns,
            is_final: false,
            stop_elapsed_ms: None,
        };
        let ready = poll.orderer.push(closed);
        if poll.eos_drain {
            poll.drained_fragments.extend(ready);
        } else {
            for fragment in ready {
                if let Err(error) = poll.publisher.submit(fragment) {
                    if poll.publish_error.is_none() {
                        poll.publish_error = Some(error);
                    }
                }
            }
        }
    }));
}

pub(crate) fn admit_preview_frame(
    pixels: &[u8],
    start: Instant,
    readiness: Option<&CaptureReadiness>,
    active_preview: Option<&(ActiveCapturePreview, u64)>,
) {
    if pixels.len() != PREVIEW_FRAME_BYTES {
        return;
    }
    if let Some(readiness) = readiness {
        readiness.mark_first_screen_frame_delivered();
    }
    if let Some((preview, generation)) = active_preview {
        let sampled_at = Instant::now();
        if preview.claim_sample(*generation, sampled_at) {
            preview.publish_native(
                *generation,
                u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
                NativePreviewPixels {
                    width: PREVIEW_WIDTH as u32,
                    height: PREVIEW_HEIGHT as u32,
                    stride: PREVIEW_STRIDE,
                    offset: 0,
                    format: SourcePreviewPixelFormat::Bgra,
                    pixels,
                },
            );
            preview.record_sample_cost(*generation, sampled_at.elapsed());
        }
    }
}

fn ensure_close_on_exec(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if (flags & libc::FD_CLOEXEC) == 0
        && unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Refuse a GStreamer older than the oldest supported release with a sentence
/// instead of a failure deep inside the pipeline.
pub(crate) fn check_gstreamer_version() -> Result<()> {
    let (mut major, mut minor, mut micro) = (0u32, 0u32, 0u32);
    unsafe { sxc_linux_gst_version(&mut major, &mut minor, &mut micro) };
    if crate::gst_version::is_supported(major, minor) {
        Ok(())
    } else {
        Err(cap_err(
            "start GStreamer screen capture",
            crate::gst_version::too_old_sentence(major, minor, micro),
        ))
    }
}

pub(crate) fn missing_plugin(require_pipewire: bool) -> Option<&'static str> {
    let ptr = unsafe { sxc_linux_gst_missing_plugin(libc::c_int::from(require_pipewire)) };
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(ptr) }.to_str().unwrap_or("unknown"))
    }
}

/// Owned inputs of one portal-backed continuous capture.
pub(crate) struct PortalCapture {
    pub portal_remote: OwnedFd,
    pub node: u32,
    pub raw_path: String,
    pub out_dir: String,
    pub duration_ms: u64,
    pub start: Instant,
    pub stop: Arc<AtomicBool>,
    pub clock: crate::CaptureClock,
    pub checkpoints: Option<Checkpoints>,
    pub readiness: Option<CaptureReadiness>,
    pub active_preview: Option<ActiveCapturePreview>,
    pub region: Option<CaptureRegion>,
    pub region_validity: Option<LinuxRegionValidity>,
    pub source_serial: Option<u64>,
}

pub(crate) async fn capture_portal_async(
    request: PortalCapture,
) -> Result<(u64, Option<Checkpoints>)> {
    tokio::task::spawn_blocking(move || {
        capture_continuous(GstContinuousCapture {
            source: GstSource::Portal {
                portal_remote: request.portal_remote,
                node: request.node,
                source_serial: request.source_serial,
            },
            raw_path: &request.raw_path,
            out_dir: &request.out_dir,
            duration_ms: request.duration_ms,
            start: request.start,
            stop: request.stop,
            clock: request.clock,
            checkpoints: request.checkpoints,
            readiness: request.readiness,
            active_preview: request.active_preview,
            region: request.region,
            region_validity: request.region_validity,
            deadlines: StateDeadlines::default(),
        })
        .map(|outcome| (outcome.ended_ms, outcome.checkpoints))
    })
    .await
    .map_err(|e| cap_err("linux_gst_capture join", e))?
}

pub(crate) fn capture_continuous(capture: GstContinuousCapture<'_>) -> Result<CaptureOutcome> {
    let GstContinuousCapture {
        source,
        raw_path,
        out_dir,
        duration_ms,
        start,
        stop,
        clock,
        checkpoints,
        readiness,
        active_preview,
        region,
        region_validity,
        deadlines,
    } = capture;

    let source_serial = match &source {
        GstSource::Portal { source_serial, .. } => *source_serial,
        #[cfg(test)]
        GstSource::Synthetic { .. } => None,
        #[cfg(test)]
        GstSource::SyntheticRegion { source_serial, .. } => Some(*source_serial),
    };
    if region.is_some() {
        if !region_validity
            .as_ref()
            .is_some_and(LinuxRegionValidity::is_live)
        {
            return Err(cap_err(
                "start Region capture",
                "The shared display closed. Choose the area again.",
            ));
        }
        if source_serial.is_none_or(|serial| serial == 0) {
            return Err(cap_err(
                "start Region capture",
                "The shared display has no stable source serial. Choose the area again.",
            ));
        }
    }
    check_gstreamer_version()?;
    let require_pw = matches!(source, GstSource::Portal { .. });
    if let Some(missing) = missing_plugin(require_pw) {
        return Err(cap_err(
            "start GStreamer screen capture",
            format!("required GStreamer element '{missing}' is unavailable"),
        ));
    }

    let (portal_fd, node, test_caps, test_props, _held_fd): (
        RawFd,
        u32,
        Option<std::ffi::CString>,
        Option<std::ffi::CString>,
        Option<OwnedFd>,
    ) = match source {
        GstSource::Portal {
            portal_remote,
            node,
            ..
        } => {
            ensure_close_on_exec(portal_remote.as_raw_fd())
                .map_err(|error| cap_err("prepare portal PipeWire remote for GStreamer", error))?;
            (
                portal_remote.as_raw_fd(),
                node,
                None,
                None,
                Some(portal_remote),
            )
        }
        #[cfg(test)]
        GstSource::Synthetic { caps, props } => (
            -1,
            0,
            Some(CString::new(caps).map_err(|error| cap_err("synthetic test caps", error))?),
            Some(CString::new(props).map_err(|error| cap_err("synthetic test props", error))?),
            None,
        ),
        #[cfg(test)]
        GstSource::SyntheticRegion { caps, props, .. } => (
            -1,
            0,
            Some(CString::new(caps).map_err(|error| cap_err("synthetic test caps", error))?),
            Some(CString::new(props).map_err(|error| cap_err("synthetic test props", error))?),
            None,
        ),
    };

    let interval_ms = checkpoints.as_ref().map_or(0, Checkpoints::interval_ms);
    let max_fragment_ns = interval_ms.saturating_mul(1_000_000);
    let first_buffer_ms = Arc::new(AtomicU64::new(0));
    let first_buffer_seen = Arc::new(AtomicBool::new(false));
    let publisher = BackgroundGstPublisher::start(
        checkpoints,
        PathBuf::from(raw_path),
        PathBuf::from(out_dir),
        first_buffer_ms.clone(),
    )?;
    let stream_preview = active_preview.as_ref().and_then(|preview| {
        preview
            .begin_segment()
            .map(|generation| (preview.clone(), generation))
    });
    let callback_ctx = Box::new(CallbackContext {
        start,
        readiness,
        active_preview: stream_preview,
        stage_reserver: publisher.stage_reserver(),
        first_buffer_ms: first_buffer_ms.clone(),
        first_buffer_seen: first_buffer_seen.clone(),
        region_validity,
        stop: stop.clone(),
        gate: clock.pause_gate().cloned(),
    });
    let mut reason_buf = [0 as libc::c_char; 512];
    let mut left_alive: libc::c_int = 0;
    let native_region = region.map(SxcGstRegion::from_capture_region);
    let raw_ptr = unsafe {
        sxc_linux_gst_start(
            portal_fd,
            node,
            test_caps.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            test_props.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            max_fragment_ns,
            native_region
                .as_ref()
                .map_or(std::ptr::null(), |value| value as *const _),
            source_serial.unwrap_or(0),
            native_region.as_ref().map(|_| region_live_trampoline as _),
            (&*callback_ctx as *const CallbackContext) as *mut libc::c_void,
            (&*callback_ctx as *const CallbackContext) as *mut libc::c_void,
            format_location_trampoline,
            preview_trampoline,
            first_buffer_trampoline,
            admit_trampoline,
            reason_buf.as_mut_ptr(),
            reason_buf.len() as u32,
            &mut left_alive,
        )
    };
    let Some(pointer) = NonNull::new(raw_ptr) else {
        clock.stop_capture_at(&stop, Instant::now());
        if let Some(preview) = active_preview.as_ref() {
            preview.clear_current_generation();
        }
        if left_alive != 0 {
            // Native left the unretired pipeline alive; it still holds
            // callback_ctx and the portal fd.
            std::mem::forget(callback_ctx);
            std::mem::forget(_held_fd);
        }
        let reason = unsafe { CStr::from_ptr(reason_buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        return Err(cap_err(
            "start GStreamer screen capture",
            if reason.is_empty() {
                "failed to create GStreamer capture pipeline".to_string()
            } else {
                reason
            },
        ));
    };
    let mut run = NativeGstRun {
        pointer,
        stranded: false,
        stop_attempted: false,
    };
    if let Err(failure) = run.play(deadlines.start, &stop) {
        clock.stop_capture_at(&stop, Instant::now());
        if let Some(preview) = active_preview.as_ref() {
            preview.clear_current_generation();
        }
        if run.is_stranded() {
            // The helper thread still owns the pipeline and may call back or
            // touch the portal fd.
            std::mem::forget(callback_ctx);
            std::mem::forget(_held_fd);
        } else {
            let _ = retire_after_stop(run, callback_ctx, _held_fd, deadlines.stop);
        }
        return Err(failure.into_start_error());
    }
    let mut poll_ctx = PollContext {
        orderer: FragmentOrderer::default(),
        eos_drain: false,
        drained_fragments: Vec::new(),
        closed_ids: Vec::new(),
        publisher: &publisher,
        publish_error: None,
    };

    let mut ended_outside = false;
    let mut region_source_closed = false;
    let mut size_changed = false;
    let mut first_seen_at: Option<Instant> = None;
    let mut next_nudge_at: Option<Instant> = None;
    let loop_result: Result<u64> = 'capture: loop {
        let rc = unsafe {
            sxc_linux_gst_poll(
                run.ptr(),
                POLL_TIMEOUT_MS,
                fragment_closed_trampoline,
                (&mut poll_ctx as *mut PollContext<'_>) as *mut libc::c_void,
            )
        };
        if let Some(err) = poll_ctx.publish_error.take() {
            break 'capture Err(err);
        }
        if let Some(err) = publisher.failure() {
            break 'capture Err(err);
        }
        // Portal Closed can invalidate an otherwise quiet source. The crop
        // probe remains the per-buffer boundary; this poll also ends capture
        // when there is no next buffer to trigger that probe.
        let region_lost = native_region.is_some()
            && !callback_ctx
                .region_validity
                .as_ref()
                .is_some_and(LinuxRegionValidity::is_live);
        if rc < 0 && !region_lost {
            let reason = run.diagnosis();
            break 'capture Err(cap_err(
                "gst screen capture failed",
                if reason.is_empty() {
                    "GStreamer pipeline error".to_string()
                } else {
                    reason
                },
            ));
        }
        if first_seen_at.is_none() && first_buffer_seen.load(Ordering::Acquire) {
            let now = Instant::now();
            first_seen_at = Some(now);
            if interval_ms > 0 {
                // The signal queues the precise running-time split and asks
                // upstream for its first IDR. The nudge completes that GOP.
                // SAFETY: this is the one capture thread that owns `run`;
                // the native action schedules work on its already-live pipeline.
                if unsafe { sxc_linux_gst_schedule_next_split(run.ptr(), max_fragment_ns) } != 0 {
                    break 'capture Err(cap_err(
                        "schedule GStreamer checkpoint",
                        "the recorder could not schedule the next saved piece",
                    ));
                }
                next_nudge_at = Some(now + Duration::from_millis(interval_ms.saturating_add(300)));
            }
        }
        if let Some(nudge_at) = next_nudge_at {
            if Instant::now() >= nudge_at {
                // SAFETY: this same capture thread owns `run`; its encoder
                // remains live until the Stop path below.
                unsafe { sxc_linux_gst_request_keyframe(run.ptr()) };
                // SAFETY: the capture thread owns `run`, and the prior split
                // target is advanced before any Stop or pipeline teardown.
                if unsafe { sxc_linux_gst_schedule_next_split(run.ptr(), max_fragment_ns) } != 0 {
                    break 'capture Err(cap_err(
                        "schedule GStreamer checkpoint",
                        "the recorder could not schedule the next saved piece",
                    ));
                }
                next_nudge_at = Some(nudge_at + Duration::from_millis(interval_ms));
            }
        }

        let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        if rc > 0 || region_lost || stop.load(Ordering::Acquire) || elapsed >= duration_ms {
            let stop_elapsed_ms = elapsed;
            // The stream ended while nobody had asked for Stop: the person used
            // the system's own "stop sharing" control.
            ended_outside = rc == 1 && !region_lost && !stop.load(Ordering::Acquire);
            region_source_closed = region_lost;
            size_changed = rc == 2;
            clock.stop_capture_at(&stop, Instant::now());
            if let Some(preview) = active_preview.as_ref() {
                preview.clear_current_generation();
            }
            if !first_buffer_seen.load(Ordering::Acquire) {
                let _ = unsafe {
                    if region_source_closed {
                        sxc_linux_gst_send_region_eos(run.ptr())
                    } else {
                        sxc_linux_gst_send_eos(run.ptr())
                    }
                };
                let deadline = Instant::now() + PRE_FIRST_FRAME_EOS_TIMEOUT;
                while Instant::now() < deadline {
                    let drain_rc = unsafe {
                        sxc_linux_gst_poll(
                            run.ptr(),
                            POLL_TIMEOUT_MS,
                            fragment_closed_trampoline,
                            (&mut poll_ctx as *mut PollContext<'_>) as *mut libc::c_void,
                        )
                    };
                    if drain_rc != 0 && drain_rc != 2 {
                        break;
                    }
                }
                break 'capture Err(cap_err(
                    "capture screen",
                    if region_lost {
                        "The shared display closed before the first video frame arrived. Choose the area again."
                    } else {
                        "capture stopped before the first video frame arrived"
                    },
                ));
            }
            if rc != 1 {
                poll_ctx.eos_drain = true;
                if unsafe {
                    if region_source_closed {
                        sxc_linux_gst_send_region_eos(run.ptr())
                    } else {
                        sxc_linux_gst_send_eos(run.ptr())
                    }
                } != 0
                {
                    break 'capture Err(cap_err(
                        "stop GStreamer screen capture",
                        "failed to send EOS to GStreamer pipeline",
                    ));
                }
                let deadline = Instant::now() + EOS_DRAIN_TIMEOUT;
                loop {
                    let drain_rc = unsafe {
                        (if region_source_closed {
                            sxc_linux_gst_drain
                        } else {
                            sxc_linux_gst_poll
                        })(
                            run.ptr(),
                            POLL_TIMEOUT_MS,
                            fragment_closed_trampoline,
                            (&mut poll_ctx as *mut PollContext<'_>) as *mut libc::c_void,
                        )
                    };
                    if let Some(err) = poll_ctx.publish_error.take() {
                        break 'capture Err(err);
                    }
                    if let Some(err) = publisher.failure() {
                        break 'capture Err(err);
                    }
                    if drain_rc < 0 {
                        let reason = run.diagnosis();
                        break 'capture Err(cap_err(
                            "gst screen capture failed",
                            if reason.is_empty() {
                                "GStreamer pipeline error during stop".to_string()
                            } else {
                                reason
                            },
                        ));
                    }
                    if drain_rc == 1 {
                        break 'capture Ok(stop_elapsed_ms);
                    }
                    if Instant::now() >= deadline {
                        break 'capture Err(cap_err(
                            "stop GStreamer screen capture",
                            "timed out waiting for GStreamer EOS",
                        ));
                    }
                }
            } else {
                break 'capture Ok(stop_elapsed_ms);
            }
        }
    };

    clock.stop_capture_at(&stop, Instant::now());
    if let Some(preview) = active_preview.as_ref() {
        preview.clear_current_generation();
    }
    if loop_result.is_err() && first_buffer_seen.load(Ordering::Acquire) && !poll_ctx.eos_drain {
        // An error must not throw the open fragment away: mp4 writes its index
        // at the end of the stream, so close it with an end of stream first.
        poll_ctx.eos_drain = true;
        let _ = unsafe {
            if region_source_closed {
                sxc_linux_gst_send_region_eos(run.ptr())
            } else {
                sxc_linux_gst_send_eos(run.ptr())
            }
        };
        let deadline = Instant::now() + ERROR_EOS_TIMEOUT;
        while Instant::now() < deadline {
            let drain_rc = unsafe {
                sxc_linux_gst_drain(
                    run.ptr(),
                    POLL_TIMEOUT_MS,
                    fragment_closed_trampoline,
                    (&mut poll_ctx as *mut PollContext<'_>) as *mut libc::c_void,
                )
            };
            if drain_rc != 0 {
                break;
            }
        }
    }
    let stop_res = retire_after_stop(run, callback_ctx, _held_fd, deadlines.stop);

    let stop_elapsed_ms = match (loop_result, stop_res) {
        (Ok(ms), Ok(())) => ms,
        (Err(err), _) | (Ok(_), Err(err)) => {
            let PollContext {
                drained_fragments,
                closed_ids,
                ..
            } = poll_ctx;
            keep_what_was_closed(publisher, drained_fragments, &closed_ids, out_dir);
            return Err(err);
        }
    };

    if poll_ctx.orderer.has_pending() {
        return Err(cap_err(
            "gst screen capture failed",
            "GStreamer closed fragments out of order",
        ));
    }
    if let Some(last) = poll_ctx.drained_fragments.last_mut() {
        last.is_final = true;
        last.stop_elapsed_ms = Some(stop_elapsed_ms);
    }
    for fragment in poll_ctx.drained_fragments {
        publisher.submit(fragment)?;
    }
    let (published_checkpoints, final_end_ms) = publisher.finish(PUBLISH_FINISH_WAIT)?;
    let mut notes = Vec::new();
    if ended_outside {
        notes.push("Screen sharing ended outside Cut. The recording ends there.".into());
    }
    if region_source_closed {
        notes.push("The shared display closed or changed. The cropped part was saved. Choose the area again.".into());
    }
    if size_changed {
        notes.push("The shared screen changed size. This recording ends there. Start a new recording for the new size.".into());
    }
    // Say it where Stop collects the take's notes; the stitch adds its own later.
    crate::capture_notes::publish(std::path::Path::new(out_dir), &notes);
    Ok(CaptureOutcome {
        ended_ms: final_end_ms,
        checkpoints: published_checkpoints,
        notes,
    })
}

fn retire_after_stop(
    mut run: NativeGstRun,
    callback_ctx: Box<CallbackContext>,
    held_fd: Option<OwnedFd>,
    stop_deadline: Duration,
) -> Result<()> {
    let stop_res = run.stop_pipeline(stop_deadline);
    let stranded = run.is_stranded();
    let retired = !stranded && unsafe { sxc_linux_gst_retired(run.ptr()) != 0 };
    drop(run);
    if retired {
        drop(callback_ctx);
        drop(held_fd);
    } else {
        // A pipeline that did not stop may still call back or use the portal
        // fd, so it retains both.
        std::mem::forget(callback_ctx);
        std::mem::forget(held_fd);
    }
    stop_res
}

/// After a failure: let the checkpoint worker publish what it can within a
/// bound, then move closed fragments that were staged but not published out of
/// their staging folders so they are not deleted with them.
fn keep_what_was_closed(
    publisher: BackgroundGstPublisher,
    drained: Vec<ClosedFragment>,
    closed_ids: &[u32],
    out_dir: &str,
) {
    let keeper = publisher.allocator_handle();
    if publisher.failure().is_none() {
        for fragment in drained {
            if publisher.submit(fragment).is_err() {
                break;
            }
        }
    }
    let _ = publisher.finish(SALVAGE_WAIT);
    keeper.keep_closed(closed_ids, std::path::Path::new(out_dir));
}

#[cfg(test)]
#[path = "linux_gst_rig_support.rs"]
mod linux_gst_rig_support;
#[cfg(test)]
#[path = "linux_gst_message_tests.rs"]
mod message_tests;
#[cfg(test)]
#[path = "linux_gst_rig_tests.rs"]
mod rig_tests;
#[cfg(test)]
#[path = "linux_gst_state_tests.rs"]
mod state_tests;
#[cfg(test)]
#[path = "linux_gst_survival_tests.rs"]
mod survival_tests;
#[cfg(test)]
#[path = "linux_gst_capture_tests.rs"]
mod tests;
