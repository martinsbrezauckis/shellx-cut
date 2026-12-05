//! Commands cross threads; only the recording worker owns files and acknowledgements.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::macos_screen_writer::ScreenWriter;
use crate::{
    CaptureConfig, PauseGate, PauseHandle, RecordingStream, StreamAcknowledgement, StreamBoundary,
    StreamBoundaryKind,
};

#[derive(Clone)]
pub(super) struct Command {
    pub boundary: StreamBoundary,
    pub at: Instant,
}

#[derive(Default)]
struct Mailbox {
    command: Option<Command>,
    reply: Option<StreamAcknowledgement>,
    generation: u64,
    refusal: Option<(u64, String)>,
}

pub(super) struct ScreenPause {
    writer: ScreenWriter,
    gate: PauseGate,
    stop: Arc<AtomicBool>,
    preview: Option<crate::active_capture_preview::ActiveCapturePreview>,
    mailbox: Mutex<Mailbox>,
}

impl PauseHandle for ScreenPause {
    fn stream(&self) -> RecordingStream {
        RecordingStream::ScreenVideo
    }

    fn requires_resume_activation(&self) -> bool {
        true
    }

    fn resume_refusal_reason(&self, generation: u64) -> Option<String> {
        self.mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .refusal
            .as_ref()
            .filter(|(at, _)| *at == generation)
            .map(|(_, reason)| reason.clone())
    }

    fn request_boundary(&self, boundary: &StreamBoundary, at: Instant) -> Result<(), String> {
        let mut mailbox = self
            .mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.stop.load(Ordering::Acquire) {
            return Err("This recording is ending. Pause and resume are unavailable.".into());
        }
        if !boundary.streams().contains(&self.stream())
            || boundary.generation <= mailbox.generation
            || mailbox.command.is_some()
            || mailbox.reply.is_some()
        {
            return Err("The screen is still completing an earlier pause command.".into());
        }
        let at = if boundary.kind == StreamBoundaryKind::Pause {
            self.gate.closed_at().map_or(at, |pressed| pressed.min(at))
        } else {
            at
        };
        if boundary.kind == StreamBoundaryKind::Pause {
            // This happens on the sender, even while the worker is publishing
            // an earlier part. Appending a picture reads this same cutoff.
            self.writer.request_stop_at(at);
            if let Some(preview) = self.preview.as_ref() {
                preview.clear_current_generation();
            }
        }
        mailbox.refusal = None;
        mailbox.generation = boundary.generation;
        mailbox.command = Some(Command {
            boundary: boundary.clone(),
            at,
        });
        Ok(())
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        if self.stop.load(Ordering::Acquire) {
            return None;
        }
        self.mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .reply
            .take()
    }
}

impl ScreenPause {
    pub(super) fn take(&self) -> Option<Command> {
        self.mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .command
            .take()
    }

    pub(super) fn refuse(&self, command: &Command, reason: String) {
        let mut mailbox = self
            .mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let generation = command.boundary.generation;
        mailbox.refusal = Some((generation, resume_refusal_message(&reason)));
        mailbox.reply = Some(StreamAcknowledgement::ResumeRefused {
            stream: RecordingStream::ScreenVideo,
            generation,
        });
    }

    pub(super) fn reply(&self, command: &Command, refused: bool) {
        let mut mailbox = self
            .mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stream = RecordingStream::ScreenVideo;
        let generation = command.boundary.generation;
        mailbox.reply = Some(match command.boundary.kind {
            StreamBoundaryKind::Pause => StreamAcknowledgement::PauseSealed { stream, generation },
            StreamBoundaryKind::Resume if refused => {
                StreamAcknowledgement::ResumeRefused { stream, generation }
            }
            StreamBoundaryKind::Resume => StreamAcknowledgement::ResumeReady { stream, generation },
        });
    }
}

pub(super) fn resume_refusal_message(cause: &str) -> String {
    if cause == crate::capture_clock::RESUME_SAVE_REFUSAL {
        return cause.to_owned();
    }
    let cause = cause.trim().trim_end_matches('.');
    format!("Can't resume: {cause}. The recording is still paused. Choose another source or Stop to save what you recorded.")
}

pub(super) struct PauseControl {
    pub gate: PauseGate,
    pub screen: Arc<ScreenPause>,
    audio: Vec<Arc<super::audio_pause::AudioPause>>,
}

impl PauseControl {
    pub(super) fn register(
        cfg: &CaptureConfig,
        writer: &ScreenWriter,
        stop: &Arc<AtomicBool>,
    ) -> Result<Option<Self>, String> {
        let Some(clock) = cfg.clock.as_ref() else {
            return Ok(None);
        };
        let Some(gate) = clock.pause_gate().cloned() else {
            return Ok(None);
        };
        if cfg.checkpoint.is_none() {
            return Err("Pause needs this recording's recoverable picture parts. Start the recording again.".into());
        }
        let screen = Arc::new(ScreenPause {
            writer: writer.clone(),
            gate: gate.clone(),
            stop: stop.clone(),
            preview: cfg.active_preview.clone(),
            mailbox: Mutex::default(),
        });
        clock.register_pause_handle(screen.clone())?;
        let mut audio = Vec::new();
        for (selected, stream) in [
            (cfg.audio, RecordingStream::MicrophoneAudio),
            (cfg.system_audio, RecordingStream::SystemAudio),
        ] {
            if selected {
                let handle = Arc::new(super::audio_pause::AudioPause::new(
                    stream,
                    gate.clone(),
                    stop.clone(),
                ));
                clock.register_pause_handle(handle.clone())?;
                audio.push(handle);
            }
        }
        Ok(Some(Self {
            gate,
            screen,
            audio,
        }))
    }

    pub(super) fn observe_audio(&self, ready: &dyn Fn(RecordingStream) -> bool) {
        for handle in &self.audio {
            handle.observe(ready(handle.stream()));
        }
    }
}
