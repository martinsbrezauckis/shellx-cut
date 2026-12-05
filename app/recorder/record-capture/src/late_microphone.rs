//! A microphone first selected at a paused cut. The native input is reserved
//! only after the person's explicit choice; one writer owns mic.wav until Stop.

use crate::{
    MicrophoneCaptureOutcome, MicrophoneSource, PauseGate, PauseHandle, RecordingStream,
    RollingAudioLevel, StreamAcknowledgement, StreamBoundary, StreamBoundaryKind,
};
use record_core::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

type Worker = JoinHandle<Result<crate::mic::CapturedMicrophone>>;

#[derive(Debug)]
struct State {
    worker: Option<Worker>,
    pending: Option<StreamBoundary>,
    latest_generation: u64,
}

/// A live worker and its exact pause acknowledgement channel. The server
/// retains this owner through Stop, while its pause registry holds an Arc.
#[derive(Debug)]
pub struct LateMicrophoneCapture {
    state: Mutex<State>,
    gate: PauseGate,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl LateMicrophoneCapture {
    pub fn start(
        path: String,
        source: &MicrophoneSource,
        stop: Arc<AtomicBool>,
        capture_started: Instant,
        level: Option<Arc<RollingAudioLevel>>,
        gate: PauseGate,
    ) -> Result<Arc<Self>> {
        let reserved = crate::mic_endpoint::reserve_microphone_capture(source)?;
        let ready = Arc::new(AtomicBool::new(false));
        let worker = crate::mic_endpoint::spawn_reserved_microphone_capture_with_pause_gate(
            path,
            Arc::clone(&stop),
            Arc::clone(&ready),
            capture_started,
            reserved,
            level,
            gate.clone(),
        );
        Ok(Arc::new(Self {
            state: Mutex::new(State {
                worker: Some(worker),
                pending: None,
                latest_generation: 0,
            }),
            gate,
            ready,
            stop,
        }))
    }

    pub fn finish(&self) -> (Option<String>, MicrophoneCaptureOutcome) {
        let worker = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .worker
            .take();
        crate::microphone_result::finish(true, worker)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn is_open(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
            && self
                .state
                .lock()
                .ok()
                .and_then(|state| state.worker.as_ref().map(|worker| !worker.is_finished()))
                .unwrap_or(false)
    }
}

impl PauseHandle for LateMicrophoneCapture {
    fn stream(&self) -> RecordingStream {
        RecordingStream::MicrophoneAudio
    }

    fn resume_refusal_reason(&self, _generation: u64) -> Option<String> {
        let state = self.state.lock().ok()?;
        state
            .worker
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            .then(|| "The selected microphone stopped before this Resume.".into())
    }

    fn request_boundary(
        &self,
        boundary: &StreamBoundary,
        _at: Instant,
    ) -> std::result::Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err(
                "The microphone is no longer recording. Stop to save what was recorded.".into(),
            );
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Microphone controls are unavailable.")?;
        if !boundary
            .streams()
            .contains(&RecordingStream::MicrophoneAudio)
            || boundary.generation <= state.latest_generation
            || state.pending.is_some()
        {
            return Err("The microphone is still finishing its previous pause or resume.".into());
        }
        state.latest_generation = boundary.generation;
        state.pending = Some(boundary.clone());
        Ok(())
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        let mut state = self.state.lock().ok()?;
        let boundary = state.pending.as_ref()?;
        if self.stop.load(Ordering::Acquire) {
            return None;
        }
        let live = state
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished());
        let response = match boundary.kind {
            StreamBoundaryKind::Pause
                if self
                    .gate
                    .audio_is_quiescent(RecordingStream::MicrophoneAudio) =>
            {
                StreamAcknowledgement::PauseSealed {
                    stream: RecordingStream::MicrophoneAudio,
                    generation: boundary.generation,
                }
            }
            StreamBoundaryKind::Pause => return None,
            StreamBoundaryKind::Resume if !live => StreamAcknowledgement::ResumeRefused {
                stream: RecordingStream::MicrophoneAudio,
                generation: boundary.generation,
            },
            StreamBoundaryKind::Resume if self.ready.load(Ordering::Acquire) => {
                StreamAcknowledgement::ResumeReady {
                    stream: RecordingStream::MicrophoneAudio,
                    generation: boundary.generation,
                }
            }
            StreamBoundaryKind::Resume => return None,
        };
        state.pending.take();
        Some(response)
    }
}
