//! Nonblocking screen commands; only the capture worker produces acknowledgements.

use crate::{
    PauseHandle, RecordingStream, StreamAcknowledgement, StreamBoundary, StreamBoundaryKind,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone)]
pub(crate) struct Command {
    pub(crate) boundary: StreamBoundary,
    pub(crate) at: Instant,
}

#[derive(Default)]
struct State {
    generation: u64,
    pending: Option<Command>,
    ack: Option<StreamAcknowledgement>,
    paused: bool,
    resume_ready: bool,
    waiting: bool,
    refusal: Option<String>,
}

pub(crate) struct ScreenPauseHandle {
    state: Mutex<State>,
    stop: Arc<AtomicBool>,
}

impl ScreenPauseHandle {
    pub(crate) fn new(stop: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            stop,
        })
    }

    pub(crate) fn take_command(&self) -> Option<Command> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending
            .take()
    }

    pub(crate) fn acknowledge(&self, command: &Command, resumed: bool) {
        self.complete(command, resumed, None);
    }

    pub(crate) fn refuse(&self, command: &Command, cause: String) {
        self.complete(command, false, Some(cause));
    }

    fn complete(&self, command: &Command, resumed: bool, refusal: Option<String>) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.stop.load(Ordering::Acquire) || state.generation != command.boundary.generation {
            return;
        }
        let stream = RecordingStream::ScreenVideo;
        let generation = state.generation;
        state.paused = command.boundary.kind == StreamBoundaryKind::Pause || !resumed;
        state.resume_ready = command.boundary.kind == StreamBoundaryKind::Resume && resumed;
        state.waiting = false;
        state.refusal = refusal;
        state.ack = Some(match command.boundary.kind {
            StreamBoundaryKind::Pause => StreamAcknowledgement::PauseSealed { stream, generation },
            StreamBoundaryKind::Resume if resumed => {
                StreamAcknowledgement::ResumeReady { stream, generation }
            }
            StreamBoundaryKind::Resume => {
                StreamAcknowledgement::ResumeRefused { stream, generation }
            }
        });
    }
}

impl PauseHandle for ScreenPauseHandle {
    fn stream(&self) -> RecordingStream {
        RecordingStream::ScreenVideo
    }

    fn requires_resume_activation(&self) -> bool {
        true
    }

    fn resume_refusal_reason(&self, generation: u64) -> Option<String> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (state.generation == generation)
            .then(|| state.refusal.clone())
            .flatten()
    }

    fn request_boundary(&self, boundary: &StreamBoundary, at: Instant) -> Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err("This recording is ending. Pause and resume are unavailable.".into());
        }
        if !boundary.streams().contains(&self.stream()) {
            return Err("The screen is not part of this recording.".into());
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.waiting || state.ack.is_some() || boundary.generation <= state.generation {
            return Err("The recording is still finishing its previous pause or resume.".into());
        }
        if (boundary.kind == StreamBoundaryKind::Resume && !state.paused && !state.resume_ready)
            || (boundary.kind == StreamBoundaryKind::Pause && state.paused)
        {
            return Err("The recording is not ready for that pause or resume.".into());
        }
        state.generation = boundary.generation;
        state.refusal = None;
        state.pending = Some(Command {
            boundary: boundary.clone(),
            at,
        });
        state.waiting = true;
        Ok(())
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        if self.stop.load(Ordering::Acquire) {
            return None;
        }
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ack
            .take()
    }
}
