//! A sound reply requires an open worker and completion of its last packet.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::{
    PauseGate, PauseHandle, RecordingStream, StreamAcknowledgement, StreamBoundary,
    StreamBoundaryKind,
};

/// Keep ordinary callers on their original source/level path. Pause-capable
/// takes pass the shared gate into the same selected microphone worker.
pub(crate) fn spawn_microphone(
    cfg: &crate::CaptureConfig,
    out_dir: &str,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    started: Instant,
    gate: Option<PauseGate>,
) -> std::thread::JoinHandle<record_core::Result<crate::mic::CapturedMicrophone>> {
    let path = format!("{out_dir}/mic.wav");
    let source = cfg.microphone_source.clone();
    if let Some(gate) = gate {
        return crate::mic_endpoint::spawn_microphone_capture_with_pause_gate(
            path,
            source,
            stop,
            ready,
            started,
            None,
            cfg.microphone_level.clone(),
            Some(gate),
        );
    }
    match cfg.microphone_level.clone() {
        Some(level) => crate::mic_endpoint::spawn_microphone_capture_with_level(
            path, source, stop, ready, started, level,
        ),
        None => crate::mic_endpoint::spawn_microphone_capture(path, source, stop, ready, started),
    }
}

pub(super) struct AudioPause {
    stream: RecordingStream,
    gate: PauseGate,
    stop: Arc<AtomicBool>,
    ready: AtomicBool,
    pending: Mutex<(u64, Option<StreamBoundary>)>,
}

impl AudioPause {
    pub(super) fn new(stream: RecordingStream, gate: PauseGate, stop: Arc<AtomicBool>) -> Self {
        Self {
            stream,
            gate,
            stop,
            ready: AtomicBool::new(false),
            pending: Mutex::new((0, None)),
        }
    }

    pub(super) fn observe(&self, ready: bool) {
        self.ready.store(ready, Ordering::Release);
    }
}

impl PauseHandle for AudioPause {
    fn stream(&self) -> RecordingStream {
        self.stream
    }

    fn request_boundary(&self, boundary: &StreamBoundary, _: Instant) -> Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err("This recording is ending. Pause and resume are unavailable.".into());
        }
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !boundary.streams().contains(&self.stream)
            || boundary.generation <= pending.0
            || pending.1.is_some()
        {
            return Err("The sound is still completing an earlier pause command.".into());
        }
        pending.0 = boundary.generation;
        pending.1 = Some(boundary.clone());
        Ok(())
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        if self.stop.load(Ordering::Acquire) || !self.gate.is_paused() {
            return None;
        }
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let boundary = pending.1.as_ref()?;
        let stream = self.stream;
        let generation = boundary.generation;
        let ready = self.ready.load(Ordering::Acquire);
        let reply = match boundary.kind {
            StreamBoundaryKind::Pause if self.gate.audio_is_quiescent(stream) => {
                // A failed/closed sound source also writes nothing. It cannot
                // claim ResumeReady below, but need not strand screen Pause.
                StreamAcknowledgement::PauseSealed { stream, generation }
            }
            StreamBoundaryKind::Pause => return None,
            StreamBoundaryKind::Resume if ready => {
                StreamAcknowledgement::ResumeReady { stream, generation }
            }
            StreamBoundaryKind::Resume => {
                StreamAcknowledgement::ResumeRefused { stream, generation }
            }
        };
        pending.1 = None;
        Some(reply)
    }
}
