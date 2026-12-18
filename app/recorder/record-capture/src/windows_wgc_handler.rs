//! Private Windows Graphics Capture encoder and selected-window lifecycle adapter.
//!
//! This keeps the callback-owned source-close conclusion next to the native
//! callback that observes it. The outer Windows capture owner remains
//! responsible for selected-source admission and all terminal Stop boundaries.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use record_core::Result;
use windows_capture::{
    capture::{CaptureControl, Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
};

use crate::windows_writer_rotation::frame_clock::{admit_then, GateFrameClock};
use crate::{
    region_geometry::NativePixelCrop, windows::cap_err, windows_wgc_run::WgcNativeControl,
    windows_wgc_timing::WgcTimingRecorder, CaptureReadiness, CaptureSourceLifecycle,
};

pub(crate) fn stop_with_held_sample(
    control: CaptureControl<Handler, <Handler as GraphicsCaptureApiHandler>::Error>,
    stop_at: Instant,
) -> Result<()> {
    // Native stop posts WM_QUIT and joins without calling on_closed. Retain
    // the callback owner through that join and use this pre-join observation
    // as the final pixel boundary. A failed native Stop cannot append a hold.
    let callback = control.callback();
    control
        .stop()
        .map_err(|error| cap_err("finalize WGC checkpoint", error))?;
    let finished = callback
        .lock()
        .finish_after_control_stop(stop_at)
        .map_err(|error| cap_err("finalize WGC checkpoint", error));
    finished
}

pub(crate) struct LiveWgcControl {
    pub(crate) close: Option<crate::windows_writer_rotation::CloseCapture>,
    pub(crate) source_lifecycle: Option<CaptureSourceLifecycle>,
    pub(crate) rotate: Option<crate::windows_writer_rotation::RotateWriter>,
    pub(crate) take_writer: Option<crate::windows_writer_rotation::TakeWriter>,
    pub(crate) take_empty_writer: Option<crate::windows_writer_rotation::TakeEmptyWriter>,
    pub(crate) insert_writer: Option<crate::windows_writer_rotation::InsertWriter>,
    pub(crate) source_closed: Arc<AtomicBool>,
    pub(crate) capture_halted: Arc<AtomicBool>,
    /// True between Resume preparation and native activation resolution.
    pub(crate) resume_activation_pending: Arc<AtomicBool>,
    pub(crate) picture_suspended: Arc<AtomicBool>,
    pub(crate) effects: Option<SessionEffects>,
}

impl LiveWgcControl {
    pub(crate) fn suspend_picture(&self, suspended: bool) {
        self.picture_suspended.store(suspended, Ordering::Release);
    }

    pub(crate) fn close_at(&mut self, boundary: Instant) -> Result<()> {
        self.close_inner(Some(boundary))
    }

    fn close_inner(&mut self, boundary: Option<Instant>) -> Result<()> {
        if let Some(lifecycle) = self.source_lifecycle.as_ref() {
            lifecycle.expect_segment_close();
        }
        self.close
            .take()
            .ok_or_else(|| cap_err("finalize WGC checkpoint", "WGC control already closed"))?(
            boundary,
        )
    }

    pub(crate) fn rotate_writer(
        &mut self,
        next: crate::windows_writer_rotation::WriterSwap,
    ) -> Result<crate::windows_writer_rotation::WriterRotation> {
        self.rotate.as_mut().ok_or_else(|| {
            cap_err(
                "rotate recording writer",
                "capture does not support writer rotation",
            )
        })?(next)
    }
}

impl Drop for LiveWgcControl {
    fn drop(&mut self) {
        if self.close.is_some() {
            let _ = self.close();
        }
    }
}

impl WgcNativeControl for LiveWgcControl {
    fn close(&mut self) -> Result<()> {
        self.close_inner(None)
    }
}

/// Encoder flags handed to the WGC callback (its `new` builds the encoder).
#[derive(Clone)]
pub(crate) struct EncFlags {
    pub(crate) pause_gate: Option<crate::PauseGate>,
    pub(crate) terminal_gate: Option<crate::pause_gate::PauseGateCloser>,
    pub(crate) source_closed: Arc<AtomicBool>,
    pub(crate) source_epoch: Option<u64>,
    pub(crate) resume_activation_pending: Arc<AtomicBool>,
    pub(crate) picture_suspended: Arc<AtomicBool>,
    pub(crate) window_clicks: Option<crate::windows_window_clicks::WindowClickCapture>,
    pub(crate) window_capture: bool,
    pub(crate) fit_to_recording: bool,
    pub(crate) w: u32,
    pub(crate) h: u32,
    pub(crate) fps: u32,
    pub(crate) path: String,
    pub(crate) crop: Option<NativePixelCrop>,
    pub(crate) stage: Option<record_recovery::SharedPrivateStaging>,
    pub(crate) readiness: Option<CaptureReadiness>,
    pub(crate) source_lifecycle: Option<CaptureSourceLifecycle>,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) timing: Option<WgcTimingRecorder>,
    pub(crate) timed_clock: Option<(
        Instant,
        crate::windows_wgc_clock_origin::QpcCaptureOrigin,
        i64,
    )>,
    pub(crate) first_frame: Option<crate::windows_first_frame::WindowsFirstFrameAnchor>,
    pub(crate) active_preview: Option<(crate::active_capture_preview::ActiveCapturePreview, u64)>,
}

/// `windows-capture` handler: frames enter the encoder and a closed exact
/// window can conclude source loss before the outer wait loop exits.
pub(crate) struct Handler {
    pause_gate: Option<crate::PauseGate>,
    terminal_gate: Option<crate::pause_gate::PauseGateCloser>,
    source_closed: Arc<AtomicBool>,
    source_epoch: Option<u64>,
    resume_activation_pending: Arc<AtomicBool>,
    picture_suspended: Arc<AtomicBool>,
    gate_frame_clock: Option<GateFrameClock>,
    window_clicks: Option<crate::windows_window_clicks::WindowClickCapture>,
    window_capture: bool,
    fit_to_recording: bool,
    encoder: Option<crate::windows_wgc_encoder::WgcVideoEncoder>,
    crop: Option<NativePixelCrop>,
    readiness: Option<CaptureReadiness>,
    source_lifecycle: Option<CaptureSourceLifecycle>,
    stop: Arc<AtomicBool>,
    timing: Option<WgcTimingRecorder>,
    first_frame: Option<crate::windows_first_frame::WindowsFirstFrameAnchor>,
    active_preview: Option<(crate::active_capture_preview::ActiveCapturePreview, u64)>,
    preview_started: Instant,
}

mod effects;
mod writers;
pub(crate) use effects::{HandlerEffects, SessionEffects};

impl GraphicsCaptureApiHandler for Handler {
    type Flags = EncFlags;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(ctx: Context<Self::Flags>) -> std::result::Result<Self, Self::Error> {
        let flags = ctx.flags;
        let gate_frame_clock = flags
            .pause_gate
            .as_ref()
            .map(|_| GateFrameClock::sample().map_err(std::io::Error::other))
            .transpose()?;
        let encoder = crate::windows_wgc_encoder::WgcVideoEncoder::new_with_clock(
            flags.w,
            flags.h,
            flags.fps,
            std::path::Path::new(&flags.path),
            flags.timed_clock,
            flags.stage,
        )?;
        Ok(Self {
            pause_gate: flags.pause_gate,
            terminal_gate: flags.terminal_gate,
            source_closed: flags.source_closed,
            source_epoch: flags.source_epoch,
            resume_activation_pending: flags.resume_activation_pending,
            picture_suspended: flags.picture_suspended,
            gate_frame_clock,
            encoder: Some(encoder),
            window_clicks: flags.window_clicks,
            window_capture: flags.window_capture,
            fit_to_recording: flags.fit_to_recording,
            crop: flags.crop,
            readiness: flags.readiness,
            source_lifecycle: flags.source_lifecycle,
            stop: flags.stop,
            timing: flags.timing,
            first_frame: flags.first_frame,
            active_preview: flags.active_preview,
            preview_started: Instant::now(),
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _control: InternalCaptureControl,
    ) -> std::result::Result<(), Self::Error> {
        if self.picture_suspended.load(Ordering::Acquire) {
            return Ok(());
        }
        // Terminal Stop closes every picture path before anything is copied
        // or offered; the check after the offer only guards the preview.
        if self
            .pause_gate
            .as_ref()
            .is_some_and(crate::PauseGate::is_terminal)
        {
            return Ok(());
        }
        if let Some(encoder) = self.encoder.as_mut() {
            // Until the owner admits this Resume, the first picture is
            // held in memory and the encoder receives nothing.
            let pending = self.resume_activation_pending.load(Ordering::Acquire);
            encoder.set_holding(pending);
            let resume_origin = if pending {
                let Some(origin) = encoder.timed_origin() else {
                    return Ok(());
                };
                Some(origin)
            } else {
                None
            };
            let sample = if self.timing.is_some() || self.first_frame.is_some() {
                Some(
                    frame
                        .timestamp()
                        .map(|timestamp| (timestamp.Duration, Instant::now()))?,
                )
            } else {
                None
            };
            let geometry = self
                .window_clicks
                .as_ref()
                .and_then(|clicks| clicks.geometry());
            let mut window_fit = None;
            // Gate and native frame time are checked before any pixel copy or
            // queueing, also for a late callback stamped inside a pause but
            // delivered after Resume. Reading the timestamp copies no pixels.
            let native = frame.timestamp().ok().map(|timestamp| timestamp.Duration);
            let sent = admit_then(
                self.gate_frame_clock.as_ref(),
                self.pause_gate.as_ref(),
                self.first_frame.is_some(),
                native,
                resume_origin,
                || -> std::result::Result<bool, Self::Error> {
                    if self.window_capture || self.fit_to_recording {
                        window_fit = encoder.send_fitted_frame(frame, self.crop)?;
                        Ok(window_fit.is_some())
                    } else {
                        encoder.send_frame(frame, self.crop)
                    }
                },
            );
            let accepted = sent.transpose()?.unwrap_or(false);
            if !accepted {
                return Ok(());
            }
            if let Some(anchor) = self.first_frame.take() {
                let (native_hns, callback_at) =
                    sample.ok_or("missing WGC frame timestamp for first frame")?;
                let (origin_instant, qpc_origin) =
                    anchor.admit_first_frame(native_hns, callback_at)?;
                encoder.set_timed_origin(origin_instant, qpc_origin);
                if let Some(timing) = &self.timing {
                    timing.set_origin(origin_instant);
                }
            }
            if let (Some(timing), Some((native_timestamp_100ns, callback_at))) =
                (&self.timing, sample)
            {
                timing.accepted_frame(native_timestamp_100ns, callback_at);
            }
            if self
                .pause_gate
                .as_ref()
                .is_some_and(crate::PauseGate::is_paused)
            {
                return Ok(());
            }
            if let (Some(clicks), Some(fit)) = (self.window_clicks.as_ref(), window_fit) {
                clicks.accepted_frame(geometry, frame.width(), frame.height(), fit);
            }
            // WGC delivered a native frame and the encoder accepted it. A
            // callback/start success alone is not enough for readiness.
            if let Some(readiness) = self.readiness.as_ref() {
                readiness.mark_first_screen_frame_delivered();
            }
            if let Some((preview, generation)) = self.active_preview.as_ref() {
                preview.observe_wgc_frame(*generation, frame, self.preview_started, self.crop);
            }
        }
        Ok(())
    }

    fn on_closed(&mut self) -> std::result::Result<(), Self::Error> {
        self.source_closed.store(true, Ordering::Release);
        // A source disappearing during a pause refuses the next Resume. It
        // must not destroy the saved prefix or turn Pause into an implicit Stop.
        if self.first_frame.is_none()
            && self
                .pause_gate
                .as_ref()
                .is_some_and(|gate| gate.is_paused())
        {
            return Ok(());
        }
        // Activation owns the refusal path. The coordinator will close the
        // shared gate and issue a real Pause; its writer must stay available
        // for that Pause to seal the saved prefix. A native close here is not
        // permission to turn the user's pending Resume into terminal Stop.
        if self.resume_activation_pending.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some(clicks) = self.window_clicks.as_ref() {
            clicks.source_closed();
        }
        if let Some(timing) = &self.timing {
            timing.close_callback(Instant::now());
        }
        // Callback delivery means WGC has ended, even when it was not an
        // armed exact-window closure. Revoke ready admission before waking the
        // outer owner so status cannot briefly report an ended stream as ready.
        if let Some(readiness) = self.readiness.as_ref() {
            readiness.mark_terminal();
        }
        // WGC invokes this when its GraphicsCaptureItem closes. It becomes
        // source loss only for an armed exact-window item and only before a
        // Cut-owned close; monitor and generic capture termination stay out.
        let _source_lost = self.source_lifecycle.as_ref().is_some_and(|lifecycle| {
            self.source_epoch.is_some_and(|epoch| {
                lifecycle.selected_source_closed_for_epoch(
                    epoch,
                    "The exact selected Windows window closed.",
                )
            })
        });
        // Every native close ends the shared wait.  The lifecycle transition
        // above remains the sole authority for whether this was exact-window
        // source loss rather than an ordinary terminal capture event.
        if let Some(gate) = self.terminal_gate.as_ref() {
            gate.close_terminal_and_stop_at(&self.stop, Instant::now());
        } else {
            crate::CaptureClock::new().stop_capture_at(&self.stop, Instant::now());
        }
        if let Some(encoder) = self.encoder.take() {
            let finished = encoder.finish();
            if let Some(timing) = &self.timing {
                timing.encoder_finished(Instant::now(), finished.is_ok());
            }
            finished?;
        }
        Ok(())
    }
}
