//! Bounded pause commands for the existing camera worker thread.
//!
//! The sidecar's terminal channel and shared Stop signal remain the only
//! terminal authority. This channel only carries pause/resume edges and the
//! native worker's own acknowledgements.

use record_capture::{
    PauseGate, PauseHandle, RecordingStream, StreamAcknowledgement, StreamBoundary,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub(super) type CameraCommand = (StreamBoundary, Instant);

pub(super) struct CameraPauseTransport {
    gate: PauseGate,
    stop: Arc<AtomicBool>,
    worker_alive: Arc<AtomicBool>,
    pending: AtomicBool,
    command_tx: SyncSender<CameraCommand>,
    reply_rx: Mutex<Receiver<StreamAcknowledgement>>,
    resume_refusal: Arc<Mutex<Option<(u64, String)>>>,
}

/// Held only on the camera sidecar thread. Dropping it marks that worker ended
/// even if it unwinds before the ordinary terminal hand-off.
pub(super) struct CameraPauseWorker {
    worker_alive: Arc<AtomicBool>,
    command_rx: Receiver<CameraCommand>,
    reply_tx: SyncSender<StreamAcknowledgement>,
    resume_refusal: Arc<Mutex<Option<(u64, String)>>>,
}

impl CameraPauseTransport {
    pub(super) fn new(gate: PauseGate, stop: Arc<AtomicBool>) -> (Arc<Self>, CameraPauseWorker) {
        let (command_tx, command_rx) = mpsc::sync_channel(1);
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let worker_alive = Arc::new(AtomicBool::new(true));
        let resume_refusal = Arc::new(Mutex::new(None));
        (
            Arc::new(Self {
                gate,
                stop,
                worker_alive: Arc::clone(&worker_alive),
                pending: AtomicBool::new(false),
                command_tx,
                reply_rx: Mutex::new(reply_rx),
                resume_refusal: Arc::clone(&resume_refusal),
            }),
            CameraPauseWorker {
                worker_alive,
                command_rx,
                reply_tx,
                resume_refusal,
            },
        )
    }
}

impl PauseHandle for CameraPauseTransport {
    fn stream(&self) -> RecordingStream {
        RecordingStream::CameraVideo
    }

    fn resume_refusal_reason(&self, generation: u64) -> Option<String> {
        self.resume_refusal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .filter(|(active, _)| *active == generation)
            .map(|(_, reason)| reason.clone())
    }

    fn request_boundary(&self, boundary: &StreamBoundary, at: Instant) -> Result<(), String> {
        if !boundary.streams().contains(&RecordingStream::CameraVideo) {
            return Err("This recording did not select the camera stream.".into());
        }
        if !self.gate.is_paused() {
            return Err("The camera pause gate is open; this boundary is not pending.".into());
        }
        if self.stop.load(Ordering::Acquire) || !self.worker_alive.load(Ordering::Acquire) {
            return Err("The camera worker has ended. Stop to save the recorded part.".into());
        }
        if self
            .pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("The camera pause command is still pending.".into());
        }
        match self.command_tx.try_send((boundary.clone(), at)) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.pending.store(false, Ordering::Release);
                Err(match error {
                    TrySendError::Full(_) => "The camera pause command is still pending.".into(),
                    TrySendError::Disconnected(_) => {
                        "The camera worker has ended. Stop to save the recorded part.".into()
                    }
                })
            }
        }
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        let reply = self
            .reply_rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_recv()
            .ok();
        if reply.is_some() {
            self.pending.store(false, Ordering::Release);
        }
        reply
    }
}

impl CameraPauseWorker {
    pub(super) fn try_receive(&self) -> Option<CameraCommand> {
        self.command_rx.try_recv().ok()
    }

    /// Send only the result of an actual native owner operation. The server
    /// validates stream and generation before changing the take's gate.
    pub(super) fn send_reply(&self, reply: StreamAcknowledgement) -> Result<(), String> {
        self.reply_tx.try_send(reply).map_err(|error| match error {
            TrySendError::Full(_) => "The previous camera pause reply is still pending.".into(),
            TrySendError::Disconnected(_) => "The camera pause owner has ended.".into(),
        })
    }

    pub(super) fn refuse_resume(&self, generation: u64, reason: String) -> StreamAcknowledgement {
        *self
            .resume_refusal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((generation, reason));
        StreamAcknowledgement::ResumeRefused {
            stream: RecordingStream::CameraVideo,
            generation,
        }
    }
}

impl Drop for CameraPauseWorker {
    fn drop(&mut self) {
        self.worker_alive.store(false, Ordering::Release);
    }
}
