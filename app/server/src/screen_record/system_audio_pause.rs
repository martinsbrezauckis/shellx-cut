//! Nonblocking server handle for the live Windows/Linux system-sound worker.

#[cfg(any(windows, target_os = "linux"))]
use cut_core::CutError;
use record_capture::{
    AudioLevelLifecycle, PauseGate, PauseHandle, RecordingStream, RollingAudioLevel,
    StreamAcknowledgement, StreamBoundary, StreamBoundaryKind,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub(super) struct SystemAudioPauseHandle {
    gate: PauseGate,
    meter: Arc<RollingAudioLevel>,
    stop: Arc<AtomicBool>,
    finished: AtomicBool,
    pending: Mutex<Option<StreamBoundary>>,
    failure: Mutex<Option<(String, String)>>,
}

impl SystemAudioPauseHandle {
    pub(super) fn new(
        gate: PauseGate,
        meter: Arc<RollingAudioLevel>,
        stop: Arc<AtomicBool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            gate,
            meter,
            stop,
            finished: AtomicBool::new(false),
            pending: Mutex::new(None),
            failure: Mutex::new(None),
        })
    }

    pub(super) fn worker_guard(self: &Arc<Self>) -> SystemAudioPauseWorkerGuard {
        SystemAudioPauseWorkerGuard(Arc::clone(self))
    }

    pub(super) fn mark_finished(&self) {
        self.finished.store(true, Ordering::Release);
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn mark_failed(&self, error: &CutError) {
        *self
            .failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((
            error.code.clone(),
            "System sound capture could not continue.".into(),
        ));
        self.mark_finished();
    }

    pub(super) fn failure_reason(&self) -> Option<String> {
        self.failure
            .lock()
            .ok()?
            .as_ref()
            .map(|(_, reason)| reason.clone())
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn failure_is_native_source(&self) -> bool {
        self.failure
            .lock()
            .ok()
            .and_then(|failure| {
                failure
                    .as_ref()
                    .map(|(code, _)| code == record_core::error_codes::CAPTURE)
            })
            .unwrap_or(false)
    }

    fn native_was_live(&self) -> bool {
        self.meter.has_received_packet()
            && self.meter.snapshot().lifecycle == AudioLevelLifecycle::Active
    }

    fn terminal(&self) -> bool {
        self.finished.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire)
    }
}

/// Owned by the sound thread from before its clock wait through native teardown.
/// An early return or unwind cannot leave the registry believing it is live.
pub(super) struct SystemAudioPauseWorkerGuard(Arc<SystemAudioPauseHandle>);

impl Drop for SystemAudioPauseWorkerGuard {
    fn drop(&mut self) {
        self.0.mark_finished();
    }
}

impl PauseHandle for SystemAudioPauseHandle {
    fn stream(&self) -> RecordingStream {
        RecordingStream::SystemAudio
    }

    fn resume_refusal_reason(&self, _generation: u64) -> Option<String> {
        self.failure_reason()
    }

    fn request_boundary(&self, boundary: &StreamBoundary, _at: Instant) -> Result<(), String> {
        if !boundary.streams().contains(&RecordingStream::SystemAudio) {
            return Err("This recording did not select system sound.".into());
        }
        if self.stop.load(Ordering::Acquire) {
            return Err("This recording is ending. Pause and resume are unavailable.".into());
        }
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pending.is_some() {
            return Err("The system-sound pause command is still pending.".into());
        }
        *pending = Some(boundary.clone());
        Ok(())
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let boundary = pending.as_ref()?;
        let result = match boundary.kind {
            StreamBoundaryKind::Pause => {
                if self.stop.load(Ordering::Acquire) {
                    return None;
                }
                // A completed worker has no remaining writer. Its actual
                // teardown proves this boundary even if no packet ever came.
                if !self.finished.load(Ordering::Acquire)
                    && (!self.native_was_live()
                        || !self.gate.audio_is_quiescent(RecordingStream::SystemAudio))
                {
                    return None;
                }
                StreamAcknowledgement::PauseSealed {
                    stream: RecordingStream::SystemAudio,
                    generation: boundary.generation,
                }
            }
            StreamBoundaryKind::Resume => {
                if self.terminal() {
                    StreamAcknowledgement::ResumeRefused {
                        stream: RecordingStream::SystemAudio,
                        generation: boundary.generation,
                    }
                } else if !self.native_was_live() {
                    return None;
                } else if self.gate.is_paused() {
                    StreamAcknowledgement::ResumeReady {
                        stream: RecordingStream::SystemAudio,
                        generation: boundary.generation,
                    }
                } else {
                    return None;
                }
            }
        };
        *pending = None;
        Some(result)
    }
}
