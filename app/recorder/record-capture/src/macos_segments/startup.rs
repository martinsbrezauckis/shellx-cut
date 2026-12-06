//! Preserve source-loss observation while a paused take keeps Stop available.
use crate::CaptureConfig;
use screencapturekit::stream::StreamCallbacks;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

/// A callback holds a read guard through sample admission. Retirement takes
/// the write guard before a replacement can become the active screen source.
pub(crate) type StreamAdmission = Arc<RwLock<bool>>;

#[derive(Default)]
struct SourceState {
    resume_pending: bool,
    failure_reason: Option<String>,
    replacement: Option<(crate::CaptureSourceLifecycle, u64, bool)>,
}

impl SourceState {
    fn commit_replacement(&mut self) {
        if let Some((lifecycle, epoch, selected_window)) = self.replacement.take() {
            lifecycle.confirm_replacement(epoch, selected_window);
        }
        self.resume_pending = false;
    }
}

pub(crate) struct SourceStatus {
    pub(crate) live: Arc<AtomicBool>,
    state: Mutex<SourceState>,
}

impl SourceStatus {
    pub(crate) fn new() -> Self {
        Self {
            live: Arc::new(AtomicBool::new(true)),
            state: Mutex::default(),
        }
    }

    pub(crate) fn begin_resume(&self, replacement: bool) -> bool {
        // Serialize preparation, source loss and actual activation. A callback
        // cannot miss the attempt between publishing Ready and gate opening.
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.resume_pending = replacement || self.live.load(Ordering::Acquire);
        state.resume_pending
    }

    pub(super) fn replacement_started(
        &self,
        lifecycle: Option<crate::CaptureSourceLifecycle>,
        epoch: Option<u64>,
        selected_window: bool,
    ) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.failure_reason = None;
        state.replacement = lifecycle
            .zip(epoch)
            .map(|(owner, epoch)| (owner, epoch, selected_window));
        self.live.store(true, Ordering::Release);
    }

    pub(super) fn restore_previous(&self, was_live: bool, failure_reason: Option<String>) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.resume_pending = false;
        state.replacement = None;
        state.failure_reason = failure_reason;
        self.live.store(was_live, Ordering::Release);
    }

    pub(super) fn end_resume(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.resume_pending = false;
        state.replacement = None;
    }

    pub(super) fn refusal_reason(&self) -> String {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .failure_reason
            .clone()
            .unwrap_or_else(|| "the selected screen source closed".into())
    }

    /// Capture the generation BEFORE admitting a picture, so an older callback
    /// cannot settle a new attempt that started while the native append ran.
    pub(crate) fn activation_generation(&self, clock: &crate::CaptureClock) -> Option<u64> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.resume_pending || !self.live.load(Ordering::Acquire) {
            return None;
        }
        let gate = clock.pause_gate()?;
        let status = gate.resume_activation_status()?;
        (gate.screen_active_since().is_some()
            && status.failure.is_none()
            && status
                .awaiting_streams
                .contains(&crate::RecordingStream::ScreenVideo))
        .then_some(status.generation)
    }

    /// The selected replacement source is confirmed only if the gate admitted
    /// the Resume; after Stop it is not.
    pub(crate) fn commit_resume<T>(
        &self,
        clock: &crate::CaptureClock,
        generation: u64,
        first_picture_at: Instant,
        commit: impl FnOnce() -> Result<T, String>,
    ) -> Result<crate::ResumeCommit<T>, String> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.resume_pending || !self.live.load(Ordering::Acquire) {
            return Err(state
                .failure_reason
                .clone()
                .unwrap_or_else(|| "The selected screen source closed.".into()));
        }
        let result = clock.commit_screen_resume_at(generation, first_picture_at, commit)?;
        if matches!(result, crate::ResumeCommit::Admitted(_)) {
            state.commit_replacement();
        }
        Ok(result)
    }

    pub(crate) fn fail_activation(
        &self,
        clock: &crate::CaptureClock,
        generation: u64,
        at: Instant,
        reason: String,
    ) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.resume_pending {
            return false;
        }
        let cause = super::pause::resume_refusal_message(&reason);
        if clock
            .report_resume_activation_failure(generation, at, cause.clone())
            .is_ok()
        {
            state.failure_reason = Some(cause);
            state.replacement = None;
            true
        } else {
            false
        }
    }

    pub(super) fn check_writer(
        &self,
        writer: &crate::macos_screen_writer::ScreenWriter,
        clock: Option<&crate::CaptureClock>,
    ) -> Result<crate::macos_segment_frames::FrameWindow, String> {
        let clock = clock
            .cloned()
            .unwrap_or_default()
            .with_resume_activation_stream(crate::RecordingStream::ScreenVideo);
        let generation = self.activation_generation(&clock);
        match writer.window() {
            Ok(window) => Ok(window),
            Err(reason) => {
                let admitted = generation.is_some_and(|generation| {
                    self.fail_activation(
                        &clock,
                        generation,
                        Instant::now(),
                        "the first screen picture could not be saved".into(),
                    )
                });
                let already_failed = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .resume_pending
                    && clock
                        .pause_gate()
                        .and_then(|gate| gate.resume_activation_status())
                        .and_then(|status| status.failure)
                        .is_some_and(|failure| {
                            failure.stream == crate::RecordingStream::ScreenVideo
                        });
                // Only an empty replacement owned by the admitted activation
                // failure can be discarded. A closed gate alone is not proof.
                if (admitted || already_failed) && writer.clear_unstarted_resume_failure() {
                    writer.window()
                } else {
                    Err(reason)
                }
            }
        }
    }

    fn report_source_loss(clock: &crate::CaptureClock, at: Instant, cause: String) {
        let Some(gate) = clock.pause_gate() else {
            return;
        };
        let Some(status) = gate.resume_activation_status() else {
            return;
        };
        if clock
            .report_resume_activation_failure(status.generation, at, cause.clone())
            .is_ok()
        {
            return;
        }
        // If the final ACK opened between the native error instant and our
        // report, there was no valid active time before that open. Close at
        // the opening edge. P1 still rejects a newer generation or Stop.
        if let Some(opened) = gate.screen_active_since().filter(|opened| *opened > at) {
            let _ = clock.report_resume_activation_failure(status.generation, opened, cause);
        }
    }

    /// A failed Resume stays nonterminal; P2 owns the real all-stream Pause.
    fn closed_with_reason(
        &self,
        clock: &crate::CaptureClock,
        stop: &AtomicBool,
        at: Instant,
        reason: String,
    ) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.live.store(false, Ordering::Release);
        let cause = super::pause::resume_refusal_message(&reason);
        state.failure_reason = Some(reason);
        let keep_paused = !stop.load(Ordering::Acquire)
            && clock.pause_gate().is_some_and(|gate| {
                state.resume_pending
                    || (gate.is_paused() && gate.last_recording_started_at().is_some())
            });
        if keep_paused {
            if state.resume_pending {
                Self::report_source_loss(clock, at, cause);
            }
        } else {
            clock.stop_capture_at(stop, at);
        }
        keep_paused
    }
}

pub(crate) fn stream_callbacks(
    cfg: &CaptureConfig,
    stop: &Arc<AtomicBool>,
    source: &Arc<SourceStatus>,
    window_clicks: &Option<crate::macos_window_clicks::WindowClickCapture>,
    region_terminal: Option<crate::macos_region_terminal::RegionTerminalSink>,
    admission: StreamAdmission,
    source_epoch: Option<u64>,
) -> StreamCallbacks {
    let selected_window = cfg.window.is_some();
    let source_lifecycle = cfg.source_lifecycle.clone();
    if selected_window {
        if let Some(lifecycle) = source_lifecycle.as_ref() {
            if source_epoch == Some(lifecycle.current_epoch()) && source_epoch == Some(0) {
                lifecycle.arm_initial_selected_source(
                    "ScreenCaptureKit is watching the exact selected window for disappearance.",
                );
            }
        }
    }
    let source_stop = stop.clone();
    let callback_clock = cfg
        .clock
        .clone()
        .unwrap_or_default()
        .with_resume_activation_stream(crate::RecordingStream::ScreenVideo);
    let callback_source = source.clone();
    let callback_readiness = cfg.readiness.clone();
    let callback_preview = cfg.active_preview.clone();
    let callback_window_clicks = window_clicks.clone();
    StreamCallbacks::new().on_error(move |error| {
        let admitted = admission
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !*admitted {
            return;
        }
        if let Some(terminal) = region_terminal.as_ref() {
            if callback_clock
                .pause_gate()
                .is_none_or(|gate| !gate.is_paused())
            {
                terminal.record_if_unexpected(&error, &source_stop);
            }
        }
        let at = Instant::now();
        let window_lost = selected_window && crate::macos::selected_window_source_lost(&error);
        let reason = if window_lost {
            "the selected window closed or became unavailable".into()
        } else {
            "the screen capture stream ended".into()
        };
        let keep_paused =
            callback_source.closed_with_reason(&callback_clock, &source_stop, at, reason);
        if let Some(window_clicks) = callback_window_clicks.as_ref() {
            window_clicks.source_closed();
        }
        if keep_paused {
            // A failed source while paused must refuse Resume, leaving
            // Stop available to save the durable prefix.
            if let Some(preview) = callback_preview.as_ref() {
                preview.clear_current_generation();
            }
            return;
        }
        let _source_lost = window_lost
            && source_lifecycle.as_ref().is_some_and(|lifecycle| {
                source_epoch.is_some_and(|epoch| {
                    lifecycle.selected_source_closed_for_epoch(
                        epoch,
                        "The exact selected macOS window disappeared from ScreenCaptureKit.",
                    )
                })
            });
        // SCK error delivery ends this stream regardless of type. Only the
        // typed exact-window transition above can publish source_lost;
        // UserStopped, permission, encoder, and other errors remain
        // ordinary terminal capture events.
        if let Some(readiness) = callback_readiness.as_ref() {
            readiness.mark_terminal();
        }
        if let Some(preview) = callback_preview.as_ref() {
            preview.clear_current_generation();
        }
    })
}
