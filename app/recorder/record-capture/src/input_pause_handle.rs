//! Nonblocking input-stream acknowledgement after its append mutex is quiescent.
use super::InputState;
use crate::{
    PauseGate, PauseHandle, RecordingStream, StreamAcknowledgement, StreamBoundary,
    StreamBoundaryKind,
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// An owned native listener may be asked to stop, then observed to have exited.
/// `wait_for_exit` is bounded: `false` means ownership must remain retained.
pub(crate) trait NativeInputListener: Send + 'static {
    fn request_stop(&self) -> std::result::Result<(), String>;
    fn wait_for_exit(&mut self, timeout: Duration) -> std::result::Result<bool, String>;
}

impl NativeInputListener for rdevin::OwnedListener {
    fn request_stop(&self) -> std::result::Result<(), String> {
        self.request_stop().map_err(|error| error.to_string())
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> std::result::Result<bool, String> {
        rdevin::OwnedListener::wait_for_exit(self, timeout).map_err(|error| error.to_string())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnerState {
    Ready,
    Unavailable,
    Stopped,
}

#[derive(Default)]
struct Command {
    generation: u64,
    pending: Option<StreamBoundaryKind>,
}

pub(crate) struct InputPauseHandle {
    gate: PauseGate,
    command: Mutex<Command>,
    ready: Box<dyn Fn() -> Option<OwnerState> + Send + Sync>,
    on_pause: Box<dyn Fn() + Send + Sync>,
}
impl InputPauseHandle {
    pub(crate) fn new(
        gate: PauseGate,
        ready: impl Fn() -> Option<OwnerState> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            gate,
            command: Mutex::new(Command::default()),
            ready: Box::new(ready),
            on_pause: Box::new(|| {}),
        })
    }
    pub(super) fn with_pause_observer(
        mut self: Arc<Self>,
        on_pause: impl Fn() + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::get_mut(&mut self)
            .expect("new input handle has one owner")
            .on_pause = Box::new(on_pause);
        self
    }
}
impl PauseHandle for InputPauseHandle {
    fn stream(&self) -> RecordingStream {
        RecordingStream::InputEvents
    }
    fn request_boundary(&self, boundary: &StreamBoundary, _at: Instant) -> Result<(), String> {
        if !self.gate.is_paused() || !boundary.streams().contains(&self.stream()) {
            return Err(
                "Input cannot pause before the recording is ready. Stop the recording and start another.".into(),
            );
        }
        if (self.ready)() == Some(OwnerState::Stopped) {
            return Err("The input listener ended. Stop this recording and start another.".into());
        }
        let mut command = self.command.try_lock().map_err(|_| {
            "The recording is still changing. Wait a moment and try Pause or Resume again."
                .to_owned()
        })?;
        if boundary.generation <= command.generation {
            return Err("This input control is out of date. Try Pause or Resume again.".into());
        }
        if boundary.kind == StreamBoundaryKind::Pause {
            (self.on_pause)();
        }
        command.generation = boundary.generation;
        command.pending = Some(boundary.kind);
        Ok(())
    }
    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        let mut command = self.command.try_lock().ok()?;
        let kind = command.pending?;
        if !self.gate.is_paused() {
            return None;
        }
        let ready = (self.ready)()?;
        if ready == OwnerState::Stopped {
            return None;
        }
        command.pending = None;
        let stream = self.stream();
        let generation = command.generation;
        Some(match kind {
            StreamBoundaryKind::Pause => StreamAcknowledgement::PauseSealed { stream, generation },
            StreamBoundaryKind::Resume if ready == OwnerState::Ready => {
                StreamAcknowledgement::ResumeReady { stream, generation }
            }
            StreamBoundaryKind::Resume => {
                StreamAcknowledgement::ResumeRefused { stream, generation }
            }
        })
    }
}

pub(super) struct SharedNative<L>(Arc<Mutex<L>>);
impl<L> SharedNative<L> {
    pub(super) fn new(native: L) -> Self {
        Self(Arc::new(Mutex::new(native)))
    }
}
impl<L: NativeInputListener> NativeInputListener for SharedNative<L> {
    fn request_stop(&self) -> std::result::Result<(), String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .request_stop()
    }
    fn wait_for_exit(&mut self, timeout: Duration) -> std::result::Result<bool, String> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .wait_for_exit(timeout)
    }
}

pub(super) fn listener_handle<L: NativeInputListener>(
    state: &Arc<Mutex<InputState>>,
    native: Option<&SharedNative<L>>,
    gate: PauseGate,
) -> Arc<dyn PauseHandle> {
    let pause_seen = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .pause_seen
        .clone();
    let state = Arc::downgrade(state);
    let native = native.map(|native| Arc::downgrade(&native.0));
    InputPauseHandle::new(gate, move || {
        let Some(state) = state.upgrade() else {
            return Some(OwnerState::Stopped);
        };
        let Ok(state) = state.try_lock() else {
            return None;
        };
        if !state.accepting {
            return Some(OwnerState::Stopped);
        }
        // An optional hook unavailable at startup remains an explicit empty
        // input owner. A hook that exited after startup cannot resume.
        let Some(native) = native.as_ref() else {
            return Some(OwnerState::Ready);
        };
        let Some(native) = native.upgrade() else {
            return Some(OwnerState::Unavailable);
        };
        let Ok(mut native) = native.try_lock() else {
            return None;
        };
        Some(
            if matches!(native.wait_for_exit(Duration::ZERO), Ok(false)) {
                OwnerState::Ready
            } else {
                OwnerState::Unavailable
            },
        )
    })
    .with_pause_observer(move || pause_seen.store(true, std::sync::atomic::Ordering::Release))
}

/// The same CaptureClock that supplied this owner's input gate carries the
/// server callback. Ordinary ungated captures retain their existing path.
pub(crate) fn register(
    clock: Option<&crate::CaptureClock>,
    make: impl FnOnce(PauseGate) -> Arc<dyn PauseHandle>,
) -> record_core::Result<()> {
    let Some(clock) = clock else {
        return Ok(());
    };
    let Some(gate) = clock.pause_gate().cloned() else {
        return Ok(());
    };
    clock.register_pause_handle(make(gate)).map_err(|error| {
        super::listener_error("Input capture could not join pause and resume", error)
    })
}

impl<L: NativeInputListener> super::InputListener<L> {
    pub(crate) fn register_pause(
        &self,
        clock: Option<&crate::CaptureClock>,
    ) -> record_core::Result<()> {
        register(clock, |gate| self.pause_handle(gate))
    }
}
