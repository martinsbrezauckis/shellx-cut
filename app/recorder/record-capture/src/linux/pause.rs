//! Commands belong to the take coordinator; only the native worker sends replies.

pub(crate) use super::segment::{FirstPicture, SegmentGate};
use crate::{
    PauseGate, PauseHandle, RecordingStream, StreamAcknowledgement, StreamBoundary,
    StreamBoundaryKind,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Command {
    pub kind: StreamBoundaryKind,
    pub generation: u64,
    pub at: Instant,
}

#[derive(Default)]
struct Mailbox {
    command: Option<Command>,
    latest: u64,
    replied: bool,
    sealed: bool,
    finished: bool,
    replies: VecDeque<StreamAcknowledgement>,
    refusal: Option<(u64, String)>,
}

#[derive(Clone)]
pub(crate) struct WaylandPause {
    pub gate: PauseGate,
    mailbox: Arc<Mutex<Mailbox>>,
}

pub(super) struct FinishOnExit(pub Option<WaylandPause>);
impl Drop for FinishOnExit {
    fn drop(&mut self) {
        if let Some(control) = self.0.as_ref() {
            control.finish();
        }
    }
}

impl WaylandPause {
    pub fn new(gate: PauseGate) -> Self {
        Self {
            gate,
            mailbox: Arc::new(Mutex::new(Mailbox::default())),
        }
    }

    pub fn command(&self) -> Option<Command> {
        self.mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .command
    }

    pub fn frame_time(&self, at: Instant) -> Option<u64> {
        let mailbox = self.mailbox.lock().ok()?;
        if mailbox.finished
            || mailbox.command.is_some_and(|command| {
                command.kind == StreamBoundaryKind::Pause && at >= command.at
            })
        {
            return None;
        }
        self.gate.compact(at)
    }

    pub fn end_ms(&self, start: Instant, now: Instant, limit_ms: u64) -> u64 {
        let at = self
            .command()
            .filter(|command| command.kind == StreamBoundaryKind::Pause)
            .map_or(now, |command| command.at.min(now));
        let at = self.gate.closed_at().map_or(at, |closed| at.min(closed));
        millis(start, at).min(limit_ms)
    }

    /// Encoder EOF may overlap a later Pause/Stop. Its active gap holds the
    /// last accepted image, so the journal and final source end at one boundary.
    pub fn sealed_end_ms(&self, start: Instant, measured_ms: u64, limit_ms: u64) -> u64 {
        self.gate.closed_at().map_or(measured_ms, |at| {
            measured_ms.max(millis(start, at).min(limit_ms))
        })
    }

    /// The shared gate closes before the command can cross server bookkeeping.
    /// Wait for that real command; never reopen or invent a generation meanwhile.
    pub async fn await_closed_boundary(&self, stop: &AtomicBool) -> record_core::Result<()> {
        let deadline = Instant::now() + std::time::Duration::from_secs(35);
        while self.gate.closed_at().is_some()
            && !stop.load(Ordering::Acquire)
            && !self
                .command()
                .is_some_and(|command| command.kind == StreamBoundaryKind::Pause)
        {
            if Instant::now() >= deadline {
                return Err(crate::linux_runtime::cap_err("pause screen", "The pause request did not reach the screen recorder in time. Earlier parts were kept. Start a new recording."));
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        Ok(())
    }

    /// Called only after encoder EOF and durable checkpoint/pause publication.
    pub fn seal_pause(&self, generation: u64) -> bool {
        self.reply(
            generation,
            StreamBoundaryKind::Pause,
            StreamAcknowledgement::PauseSealed {
                stream: RecordingStream::ScreenVideo,
                generation,
            },
        )
    }

    /// The new consumer has negotiated video and a live encoder, but writes nothing.
    pub fn resume_ready(&self, generation: u64) -> bool {
        self.reply(
            generation,
            StreamBoundaryKind::Resume,
            StreamAcknowledgement::ResumeReady {
                stream: RecordingStream::ScreenVideo,
                generation,
            },
        )
    }

    pub fn refuse_resume_with_reason(&self, generation: u64, cause: &str) -> bool {
        if let Ok(mut mailbox) = self.mailbox.lock() {
            if mailbox
                .command
                .is_some_and(|command| command.generation == generation)
            {
                mailbox.refusal = Some((generation, resume_failure_reason(cause)));
            }
        }
        self.refuse_resume(generation)
    }

    pub fn refuse_resume(&self, generation: u64) -> bool {
        self.reply(
            generation,
            StreamBoundaryKind::Resume,
            StreamAcknowledgement::ResumeRefused {
                stream: RecordingStream::ScreenVideo,
                generation,
            },
        )
    }

    fn reply(
        &self,
        generation: u64,
        kind: StreamBoundaryKind,
        reply: StreamAcknowledgement,
    ) -> bool {
        let mut mailbox = self
            .mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if mailbox.finished
            || mailbox.replied
            || !mailbox
                .command
                .is_some_and(|command| command.generation == generation && command.kind == kind)
        {
            return false;
        }
        mailbox.replied = true;
        if kind == StreamBoundaryKind::Pause {
            mailbox.sealed = true;
        }
        mailbox.replies.push_back(reply);
        true
    }

    pub fn resumed(&self, generation: u64) {
        let mut mailbox = self
            .mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if mailbox.command.is_some_and(|command| {
            command.generation == generation && command.kind == StreamBoundaryKind::Resume
        }) {
            mailbox.command = None;
            mailbox.sealed = false;
        }
    }

    pub fn finish(&self) {
        let mut mailbox = self
            .mailbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        mailbox.finished = true;
        mailbox.command = None;
        mailbox.replies.clear();
    }
}

impl PauseHandle for WaylandPause {
    fn stream(&self) -> RecordingStream {
        RecordingStream::ScreenVideo
    }

    fn requires_resume_activation(&self) -> bool {
        true
    }

    fn resume_refusal_reason(&self, generation: u64) -> Option<String> {
        self.mailbox
            .lock()
            .ok()?
            .refusal
            .as_ref()
            .filter(|(at, _)| *at == generation)
            .map(|(_, cause)| cause.clone())
    }

    fn request_boundary(&self, boundary: &StreamBoundary, at: Instant) -> Result<(), String> {
        let mut mailbox = self.mailbox.lock().map_err(|_| {
            "Screen pause controls are unavailable. Stop and start a new recording."
        })?;
        if mailbox.finished {
            return Err("This recording has ended. Start a new recording.".into());
        }
        if !boundary.streams().contains(&self.stream()) || boundary.generation <= mailbox.latest {
            return Err("This screen pause request is no longer current. Read the recording status and try again.".into());
        }
        if boundary.kind == StreamBoundaryKind::Resume && !mailbox.sealed {
            return Err(
                "The screen has not finished pausing. Wait for Paused before resuming.".into(),
            );
        }
        if mailbox.command.is_some_and(|command| {
            !mailbox.replied
                && !(command.kind == StreamBoundaryKind::Resume
                    && boundary.kind == StreamBoundaryKind::Resume
                    && mailbox.sealed
                    && self.gate.is_paused())
        }) {
            return Err("The screen is still changing state. Wait for the recording status before trying again.".into());
        }
        mailbox.latest = boundary.generation;
        mailbox.replied = false;
        mailbox.command = Some(Command {
            kind: boundary.kind,
            generation: boundary.generation,
            at,
        });
        Ok(())
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        self.mailbox.lock().ok()?.replies.pop_front()
    }
}

pub(super) fn millis(start: Instant, at: Instant) -> u64 {
    u64::try_from(at.saturating_duration_since(start).as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn resume_failure_reason(cause: &str) -> String {
    if cause == crate::capture_clock::RESUME_SAVE_REFUSAL {
        return cause.to_owned();
    }
    let short: String = cause
        .lines()
        .next()
        .unwrap_or("the shared source is unavailable")
        .chars()
        .take(240)
        .collect();
    let short = short.trim_end().trim_end_matches('.');
    format!("Can't resume: screen capture could not restart: {short}. The recording is still paused. Choose another source or stop to save what you recorded.")
}

#[test]
fn resume_refusal_has_one_sentence_boundary() {
    let source =
        "The selected display could not be reopened. Check the screen source and try again.";
    let reason = resume_failure_reason(source);
    assert!(
        reason.contains("try again. The recording is still paused."),
        "{reason}"
    );
    assert_eq!(reason, resume_failure_reason(source.trim_end_matches('.')));
    assert_eq!(
        reason,
        resume_failure_reason(&format!("{source}  \ninternal"))
    );
    let refusal = crate::capture_clock::RESUME_SAVE_REFUSAL;
    assert_eq!(resume_failure_reason(refusal), refusal);
}
