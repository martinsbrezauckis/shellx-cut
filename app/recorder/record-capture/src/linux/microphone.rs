//! The route owns its one microphone thread and acknowledges its actual state.

use crate::linux_runtime::cap_err;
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
pub(super) struct Microphone(Arc<Mutex<Option<Worker>>>);

pub(super) fn start(
    cfg: &CaptureConfig,
    out_dir: &str,
    start: Instant,
    stop: Arc<AtomicBool>,
) -> Result<Microphone> {
    let gate = cfg
        .clock
        .as_ref()
        .and_then(crate::CaptureClock::pause_gate)
        .cloned();
    let ready = Arc::new(AtomicBool::new(false));
    let worker = if cfg.audio {
        let path = format!("{out_dir}/mic.wav");
        Some(if let Some(gate) = gate.clone() {
            crate::mic_endpoint::spawn_microphone_capture_with_pause_gate(
                path,
                cfg.microphone_source.clone(),
                stop.clone(),
                ready.clone(),
                start,
                None,
                cfg.microphone_level.clone(),
                Some(gate),
            )
        } else {
            match cfg.microphone_level.clone() {
                Some(level) => crate::mic_endpoint::spawn_microphone_capture_with_level(
                    path,
                    cfg.microphone_source.clone(),
                    stop.clone(),
                    ready.clone(),
                    start,
                    level,
                ),
                None => crate::mic_endpoint::spawn_microphone_capture(
                    path,
                    cfg.microphone_source.clone(),
                    stop.clone(),
                    ready.clone(),
                    start,
                ),
            }
        })
    } else {
        None
    };
    let microphone = Microphone(Arc::new(Mutex::new(worker)));
    if let (Some(clock), Some(gate)) = (cfg.clock.as_ref().filter(|_| cfg.audio), gate) {
        clock
            .register_pause_handle(Arc::new(Handle {
                worker: microphone.0.clone(),
                ready,
                stop,
                gate,
                boundary: Mutex::new(Mailbox::default()),
            }))
            .map_err(|error| cap_err("register microphone pause", error))?;
    }
    Ok(microphone)
}

impl Microphone {
    pub fn finish(self, requested: bool) -> (Option<String>, crate::MicrophoneCaptureOutcome) {
        let worker = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        crate::microphone_result::finish(requested, worker)
    }
}

#[derive(Default)]
struct Mailbox {
    pending: Option<StreamBoundary>,
    latest: u64,
}

struct Handle {
    worker: Arc<Mutex<Option<Worker>>>,
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    gate: PauseGate,
    boundary: Mutex<Mailbox>,
}

impl PauseHandle for Handle {
    fn stream(&self) -> RecordingStream {
        RecordingStream::MicrophoneAudio
    }

    fn request_boundary(
        &self,
        boundary: &StreamBoundary,
        _at: Instant,
    ) -> std::result::Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err("This microphone recording has ended. Start a new recording.".into());
        }
        if !boundary.streams().contains(&self.stream()) {
            return Err(
                "This pause request does not include the microphone. Read the recording status."
                    .into(),
            );
        }
        let mut mailbox = self.boundary.lock().map_err(|_| {
            "Microphone pause controls are unavailable. Stop and start a new recording."
        })?;
        if boundary.generation <= mailbox.latest {
            return Err("This microphone pause request is no longer current.".into());
        }
        if mailbox.pending.as_ref().is_some_and(|pending| {
            pending.kind != StreamBoundaryKind::Resume
                || boundary.kind != StreamBoundaryKind::Resume
                || !self.gate.is_paused()
        }) {
            return Err(
                "The microphone is still changing state. Wait for the recording status.".into(),
            );
        }
        mailbox.latest = boundary.generation;
        mailbox.pending = Some(boundary.clone());
        Ok(())
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        let mut mailbox = self.boundary.lock().ok()?;
        let boundary = mailbox.pending.as_ref()?;
        if self.stop.load(Ordering::Acquire) {
            mailbox.pending.take();
            return None;
        }
        let worker = self.worker.lock().ok()?;
        let reply = match boundary.kind {
            StreamBoundaryKind::Pause
                if self.gate.is_paused()
                    && self.gate.audio_is_quiescent(self.stream())
                    && worker.is_some() =>
            {
                StreamAcknowledgement::PauseSealed {
                    stream: self.stream(),
                    generation: boundary.generation,
                }
            }
            StreamBoundaryKind::Pause => return None,
            StreamBoundaryKind::Resume
                if self.ready.load(Ordering::Acquire)
                    && worker.as_ref().is_some_and(|worker| !worker.is_finished()) =>
            {
                StreamAcknowledgement::ResumeReady {
                    stream: self.stream(),
                    generation: boundary.generation,
                }
            }
            StreamBoundaryKind::Resume => StreamAcknowledgement::ResumeRefused {
                stream: self.stream(),
                generation: boundary.generation,
            },
        };
        mailbox.pending.take();
        Some(reply)
    }
}
