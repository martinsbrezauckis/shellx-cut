use super::CaptureClock;
use crate::{PauseGate, RecordingStream};
use std::sync::Arc;
use std::time::Instant;

pub const RESUME_SAVE_REFUSAL: &str =
    "Can't resume: The resumed recording could not be saved. Check the recording folder and try again. The recording is still paused.";

/// What the shared gate did with a Resume whose durable append succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum ResumeCommit<T> {
    /// The Resume opened: the reserved part belongs to the take.
    Admitted(T),
    /// Stop won while the append ran. Nothing opened: the owner takes the
    /// append back and publishes nothing for it.
    ClosedByStop(T),
}

/// Wake/enqueue only: never wait for the timeline, storage or a native worker.
/// State is already retained on the shared gate when this callback runs.
pub type ResumeActivationCallback = dyn Fn() + Send + Sync;

#[derive(Clone, Default)]
pub(super) struct ResumeActivationReporter {
    stream: Option<RecordingStream>,
    callback: Option<Arc<ResumeActivationCallback>>,
}

impl std::fmt::Debug for ResumeActivationReporter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResumeActivationReporter")
            .field("stream", &self.stream)
            .finish_non_exhaustive()
    }
}

impl CaptureClock {
    /// Install the server's nonblocking wake before cloning for native workers.
    /// The server must also poll retained gate status, drive a real failure Pause
    /// through its selected-stream registry, and await every PauseSealed reply.
    pub fn with_resume_activation_callback(
        mut self,
        callback: Arc<ResumeActivationCallback>,
    ) -> Self {
        self.resume_activation.callback = Some(callback);
        self
    }

    /// Bind one worker's cloned clock to its registered stream identity.
    /// Its PauseHandle must opt into requires_resume_activation at registration.
    pub fn with_resume_activation_stream(mut self, stream: RecordingStream) -> Self {
        self.resume_activation.stream = Some(stream);
        self
    }

    fn activation_reporter(&self) -> Result<(&PauseGate, RecordingStream), String> {
        let gate = self
            .pause_gate
            .as_ref()
            .ok_or_else(|| "Resume activation has no shared pause gate.".to_string())?;
        let stream = self
            .resume_activation
            .stream
            .ok_or_else(|| "Resume activation has no registered stream identity.".to_string())?;
        Ok((gate, stream))
    }

    /// Report native activation for a peer without a screen journal.
    pub fn report_resume_activation_ready(&self, generation: u64) -> Result<(), String> {
        let (gate, stream) = self.activation_reporter()?;
        if stream == RecordingStream::ScreenVideo {
            return Err("Screen Resume requires a durable checkpoint reservation.".into());
        }
        gate.report_resume_activation_ready(stream, generation)?;
        self.wake_resume_activation();
        Ok(())
    }

    /// Commit the screen reservation at the first new frame's capture time.
    /// The commit closure runs with shared admission closed and outside the
    /// gate lock: terminal Stop may win meanwhile, and then nothing is opened
    /// and the result is `ResumeCommit::ClosedByStop`.
    /// It must not acquire the gate, timeline or capture callback locks.
    pub fn commit_screen_resume_at<T>(
        &self,
        generation: u64,
        first_frame_at: Instant,
        commit: impl FnOnce() -> Result<T, String>,
    ) -> Result<ResumeCommit<T>, String> {
        let (gate, stream) = self.activation_reporter()?;
        if stream != RecordingStream::ScreenVideo {
            return Err("Only the screen owner can commit its Resume checkpoint.".into());
        }
        let result = gate.commit_resume_picture(stream, generation, first_frame_at, || {
            commit().map_err(|_| RESUME_SAVE_REFUSAL.to_owned())
        })?;
        self.wake_resume_activation();
        Ok(result)
    }

    #[cfg(any(
        all(target_os = "linux", feature = "capture-linux"),
        all(target_os = "macos", feature = "capture-macos")
    ))]
    pub(crate) fn note_screen_resume_frame(
        &self,
        generation: u64,
        at: Instant,
    ) -> Result<bool, String> {
        let (gate, _) = self.activation_reporter()?;
        gate.note_screen_resume_frame(generation, at)
    }

    /// Immediately stop private activation at failed_at and queue a real Pause
    /// for the server registry to drive. A pending probe contributes no time.
    /// Ok means admitted, NOT that workers have sealed. No timeline/storage lock
    /// is taken and no Stop is produced. Stop wins under the gate's own lock.
    /// An opted-in stream may also revoke readiness before opening: the existing
    /// paused interval stays intact and the pending Resume is cancelled. Ordinary
    /// preflight refusals may still use ResumeRefused plus resume_refusal_reason.
    pub fn report_resume_activation_failure(
        &self,
        generation: u64,
        failed_at: Instant,
        cause: String,
    ) -> Result<(), String> {
        let (gate, stream) = self.activation_reporter()?;
        gate.report_resume_activation_failure(stream, generation, failed_at, cause)?;
        self.wake_resume_activation();
        Ok(())
    }

    fn wake_resume_activation(&self) {
        if let Some(callback) = &self.resume_activation.callback {
            callback();
        }
    }
}
