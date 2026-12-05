//! Pause acknowledgements backed by the actual open microphone worker.

use crate::{
    CaptureConfig, PauseGate, PauseHandle, RecordingStream, StreamAcknowledgement, StreamBoundary,
    StreamBoundaryKind,
};
use record_core::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

type Worker = JoinHandle<Result<crate::mic::CapturedMicrophone>>;

struct State {
    worker: Option<Worker>,
    boundary: Option<StreamBoundary>,
    generation: u64,
}

pub(crate) struct MicrophonePauseOwner {
    state: Mutex<State>,
    gate: PauseGate,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl MicrophonePauseOwner {
    pub(crate) fn register(
        cfg: &CaptureConfig,
        worker: &mut Option<Worker>,
        ready: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
    ) -> Result<Option<Arc<Self>>> {
        let Some(clock) = cfg.clock.as_ref() else {
            return Ok(None);
        };
        let Some(gate) = clock.pause_gate().cloned() else {
            return Ok(None);
        };
        let Some(worker) = worker.take() else {
            return Ok(None);
        };
        let owner = Arc::new(Self {
            state: Mutex::new(State {
                worker: Some(worker),
                boundary: None,
                generation: 0,
            }),
            gate,
            ready,
            stop,
        });
        clock
            .register_pause_handle(owner.clone())
            .map_err(|cause| {
                clock.stop_capture_at(&owner.stop, Instant::now());
                super::error(&cause)
            })?;
        Ok(Some(owner))
    }

    pub(crate) fn take_worker(&self) -> Option<Worker> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .worker
            .take()
    }
}

impl PauseHandle for MicrophonePauseOwner {
    fn stream(&self) -> RecordingStream {
        RecordingStream::MicrophoneAudio
    }

    fn request_boundary(
        &self,
        boundary: &StreamBoundary,
        _at: Instant,
    ) -> std::result::Result<(), String> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.stop.load(Ordering::Acquire) {
            return Err(
                "The microphone is no longer recording. Stop to save what was recorded.".into(),
            );
        }
        if !boundary.streams().contains(&self.stream())
            || boundary.generation <= state.generation
            || state.boundary.is_some()
        {
            return Err("The microphone is still finishing its previous pause or resume.".into());
        }
        state.generation = boundary.generation;
        state.boundary = Some(boundary.clone());
        Ok(())
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.stop.load(Ordering::Acquire) {
            return None;
        }
        if state.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            let boundary = state.boundary.take()?;
            // A joined or exited worker cannot write another sample. It has
            // sealed Pause truthfully, but cannot promise a live Resume.
            return Some(match boundary.kind {
                StreamBoundaryKind::Pause => StreamAcknowledgement::PauseSealed {
                    stream: self.stream(),
                    generation: boundary.generation,
                },
                StreamBoundaryKind::Resume => StreamAcknowledgement::ResumeRefused {
                    stream: self.stream(),
                    generation: boundary.generation,
                },
            });
        }
        let boundary = state.boundary.as_ref()?;
        let ready = match boundary.kind {
            StreamBoundaryKind::Pause => self.gate.audio_is_quiescent(self.stream()),
            StreamBoundaryKind::Resume => self.ready.load(Ordering::Acquire),
        };
        if !ready {
            return None;
        }
        let boundary = state.boundary.take()?;
        let stream = self.stream();
        let generation = boundary.generation;
        Some(match boundary.kind {
            StreamBoundaryKind::Pause => StreamAcknowledgement::PauseSealed { stream, generation },
            StreamBoundaryKind::Resume => StreamAcknowledgement::ResumeReady { stream, generation },
        })
    }
}
