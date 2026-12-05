use super::*;
use crate::{ResumeActivationFailure, ResumeActivationStatus};
use std::collections::{BTreeSet, VecDeque};

/// A durable manifest edge after screen retirement. The parked screen owner
/// consumes these in capture order without joining the active stream barrier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CameraOnlyEdge {
    Pause(Instant),
}

#[derive(Debug, Clone, Default)]
pub(super) struct ActivationState {
    required: BTreeSet<RecordingStream>,
    current: Option<ResumeActivationStatus>,
    first_picture_at: Option<Instant>,
    camera_only_pending: bool,
    screen_retired: bool,
    camera_only_edges: VecDeque<CameraOnlyEdge>,
}

impl ActivationState {
    pub(super) fn has_failure(&self) -> bool {
        self.current.as_ref().is_some_and(|s| s.failure.is_some())
    }

    fn camera_only(&self) -> bool {
        self.camera_only_pending || self.screen_retired
    }

    fn remove_pending(&mut self, stream: RecordingStream) {
        self.current
            .as_mut()
            .expect("validated activation")
            .awaiting_streams
            .retain(|pending| *pending != stream);
    }

    pub(super) fn note_camera_only_pause(&mut self, at: Instant) {
        if self.screen_retired {
            self.camera_only_edges.push_back(CameraOnlyEdge::Pause(at));
        }
    }
}

impl PauseGateCloser {
    /// Expire only this pending Resume. A successful durable activation, a
    /// native refusal and terminal Stop each defeat a racing timeout.
    pub fn close_for_resume_timeout_at(&self, generation: u64, at: Instant) -> bool {
        let gate = &self.0;
        let mut snapshot = gate
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.terminal
            || snapshot.closed_at.is_some()
            || snapshot.activation.current.as_ref().is_none_or(|status| {
                status.generation != generation
                    || status.failure.is_some()
                    || status.awaiting_streams.is_empty()
            })
        {
            return false;
        }
        snapshot.closed_at = Some(at);
        gate.0.admission.fetch_or(super::CLOSED, Ordering::SeqCst);
        true
    }
}

impl PauseGate {
    /// Observe activation without taking the server's timeline/storage lock.
    /// Failure remains visible through the ensuing Pause until the next Resume.
    pub fn resume_activation_status(&self) -> Option<ResumeActivationStatus> {
        let snapshot = self.0.snapshot.read().ok()?;
        let mut status = snapshot.activation.current.clone()?;
        status.terminal = snapshot.terminal;
        Some(status)
    }

    /// Native screen admission may run privately while shared writers remain
    /// paused. Only successful activation can publish a new recording edge.
    pub(crate) fn screen_active_since(&self) -> Option<Instant> {
        let snapshot = self.0.snapshot.read().ok()?;
        if snapshot.activation.screen_retired || snapshot.activation.camera_only_pending {
            return None;
        }
        if snapshot.probe_running() {
            snapshot.resume_probe_at
        } else if !self.is_paused() {
            snapshot.last_recording_started_at
        } else {
            None
        }
    }

    /// A physical Stop is permanent even before the logical timeline catches up.
    pub fn is_terminal(&self) -> bool {
        self.0.snapshot.read().map_or(true, |s| s.terminal)
    }

    pub(crate) fn register_resume_activation(&self, stream: RecordingStream) -> Result<(), String> {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.terminal || snapshot.activation.current.is_some() {
            return Err("Resume activation must be registered before the first resume.".into());
        }
        if !snapshot.activation.required.insert(stream) {
            return Err("This stream already registered its resume activation requirement.".into());
        }
        Ok(())
    }

    pub(crate) fn arm_resume_activation(
        &self,
        generation: u64,
        extra: Option<RecordingStream>,
        camera_only: bool,
    ) {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.terminal {
            return;
        }
        snapshot.activation.first_picture_at = None;
        let mut awaiting = snapshot.activation.required.clone();
        if camera_only || snapshot.activation.screen_retired {
            awaiting.remove(&RecordingStream::ScreenVideo);
            awaiting.insert(RecordingStream::CameraVideo);
        }
        awaiting.extend(extra);
        snapshot.activation.camera_only_pending = camera_only;
        snapshot.activation.current = Some(ResumeActivationStatus {
            generation,
            awaiting_streams: awaiting.into_iter().collect(),
            failure: None,
            terminal: false,
        });
    }

    fn validate_activation(
        &self,
        snapshot: &Snapshot,
        stream: RecordingStream,
        generation: u64,
        allow_preopen: bool,
    ) -> Result<(), String> {
        if snapshot.terminal {
            return Err("This recording has stopped. Resume activation was not accepted.".into());
        }
        let Some(status) = &snapshot.activation.current else {
            return Err("No resume activation is pending for this recording.".into());
        };
        if status.generation != generation {
            return Err("This resume activation belongs to an old or unknown generation.".into());
        }
        if !status.awaiting_streams.contains(&stream) || status.failure.is_some() {
            return Err("This stream's resume activation is not pending.".into());
        }
        let preopen = allow_preopen && snapshot.clock.phase() == SessionPhase::Resuming;
        let activated_or_probing = snapshot.clock.phase() == SessionPhase::Recording
            && (!self.is_paused() || snapshot.probe_running());
        if !preopen && !activated_or_probing {
            return Err(
                "Resume has not opened capture. Report a pre-open failure through ResumeRefused."
                    .into(),
            );
        }
        Ok(())
    }

    // A revocation racing the last ordinary ResumeReady must win before BOTH
    // logical clock advancement and publication; otherwise a never-opened run
    // could accrue phantom time. Terminal closure still preserves its facts.
    pub(crate) fn complete_resume_activation(&self, at: Instant) -> crate::SessionTransitionResult {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transition = if snapshot.activation.has_failure() {
            crate::SessionTransition::ResumeAborted
        } else {
            crate::SessionTransition::ResumeCompleted
        };
        let result = snapshot.clock.apply_at(transition, at);
        if result.changed()
            && transition == SessionTransition::ResumeCompleted
            && !snapshot.terminal
        {
            if snapshot.activation.camera_only_pending
                || snapshot.activation.screen_retired
                || snapshot
                    .activation
                    .required
                    .contains(&RecordingStream::ScreenVideo)
            {
                snapshot.resume_probe_at = Some(at);
                snapshot.closed_at = None;
            } else {
                self.open_recording(&mut snapshot, at);
            }
        }
        result
    }

    pub(crate) fn report_resume_activation_ready(
        &self,
        stream: RecordingStream,
        generation: u64,
    ) -> Result<(), String> {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.validate_activation(&snapshot, stream, generation, false)?;
        if stream == RecordingStream::ScreenVideo {
            return Err("Screen Resume requires a durable checkpoint reservation.".into());
        }
        if snapshot.activation.camera_only() && stream == RecordingStream::CameraVideo {
            return Err("Camera-only Resume requires a new camera frame.".into());
        }
        snapshot.activation.remove_pending(stream);
        Ok(())
    }

    /// Retain the first private picture while waiting for the other streams.
    /// No journal or clock edge is published until the picture owner commits it.
    fn note_picture(
        &self,
        snapshot: &mut Snapshot,
        stream: RecordingStream,
        generation: u64,
        at: Instant,
    ) -> Result<bool, String> {
        self.validate_activation(snapshot, stream, generation, false)?;
        let opened = snapshot
            .resume_probe_at
            .ok_or("The Resume probe is not pending.")?;
        if at < opened {
            return Err("The first resumed frame precedes the capture opening.".into());
        }
        if snapshot.clock.active_duration_exhausted_at(opened) {
            return Err("The recording has reached its active-time limit.".into());
        }
        if snapshot.activation.camera_only() != (stream == RecordingStream::CameraVideo) {
            return Err("This stream does not own the first resumed picture.".into());
        }
        snapshot.activation.first_picture_at.get_or_insert(at);
        Ok(snapshot
            .activation
            .current
            .as_ref()
            .expect("validated activation")
            .awaiting_streams
            .len()
            == 1)
    }

    #[cfg(any(
        test,
        all(target_os = "linux", feature = "capture-linux"),
        all(target_os = "macos", feature = "capture-macos"),
        all(windows, feature = "capture-windows")
    ))]
    pub(crate) fn note_screen_resume_frame(
        &self,
        generation: u64,
        at: Instant,
    ) -> Result<bool, String> {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.note_picture(&mut snapshot, RecordingStream::ScreenVideo, generation, at)
    }

    /// The camera change/Off owner can finish its part once the private screen
    /// probe has a usable picture. The screen owner still owes the journal.
    pub fn has_screen_resume_frame(&self, generation: u64) -> bool {
        self.0.snapshot.read().is_ok_and(|snapshot| {
            snapshot.probe_running()
                && !snapshot.activation.camera_only()
                && snapshot.activation.first_picture_at.is_some()
                && snapshot.activation.current.as_ref().is_some_and(|status| {
                    status.generation == generation && status.failure.is_none()
                })
        })
    }

    pub(crate) fn commit_resume_picture<T>(
        &self,
        stream: RecordingStream,
        generation: u64,
        at: Instant,
        commit: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !self.note_picture(&mut snapshot, stream, generation, at)? {
            return Err("The other recording streams are still preparing to resume.".into());
        }
        if snapshot.activation.first_picture_at != Some(at) {
            return Err("This picture does not match the first resumed frame.".into());
        }
        // Keep admission closed while the journal lock serializes the append
        // with generation changes, timeout and terminal Stop.
        let result = commit()?;
        snapshot.activation.remove_pending(stream);
        snapshot.clock.start_resumed_recording_at(at);
        if snapshot.activation.camera_only_pending {
            snapshot.activation.screen_retired = true;
            snapshot.activation.camera_only_pending = false;
        }
        self.open_recording(&mut snapshot, at);
        Ok(result)
    }

    #[cfg(any(
        test,
        all(target_os = "linux", feature = "capture-linux"),
        all(target_os = "macos", feature = "capture-macos"),
        all(windows, feature = "capture-windows")
    ))]
    pub(crate) fn note_camera_only_picture(
        &self,
        generation: u64,
        at: Instant,
    ) -> Result<(), String> {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.note_picture(&mut snapshot, RecordingStream::CameraVideo, generation, at)?;
        Ok(())
    }

    /// The parked screen owner alone can close the durable pause at this
    /// camera frame. The camera callback never waits on the screen writer.
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "capture-linux"),
        all(target_os = "macos", feature = "capture-macos"),
        all(windows, feature = "capture-windows")
    ))]
    fn camera_only_resume_frame(&self) -> Option<(u64, Instant)> {
        let snapshot = self.0.snapshot.read().ok()?;
        let status = snapshot.activation.current.as_ref()?;
        (snapshot.probe_running()
            && snapshot.activation.camera_only()
            && status.failure.is_none()
            && status.awaiting_streams == [RecordingStream::CameraVideo])
        .then_some((status.generation, snapshot.activation.first_picture_at?))
    }

    #[cfg(any(
        test,
        all(target_os = "linux", feature = "capture-linux"),
        all(target_os = "macos", feature = "capture-macos"),
        all(windows, feature = "capture-windows")
    ))]
    pub(crate) fn service_camera_only_resume(
        &self,
        commit: impl FnOnce(u64, Instant) -> Result<(), String>,
    ) -> bool {
        let Some((generation, at)) = self.camera_only_resume_frame() else {
            return false;
        };
        match self.commit_resume_picture(RecordingStream::CameraVideo, generation, at, || {
            commit(generation, at).map_err(|_| crate::capture_clock::RESUME_SAVE_REFUSAL.to_owned())
        }) {
            Ok(()) => true,
            Err(cause) => {
                let _ = self.report_resume_activation_failure(
                    RecordingStream::CameraVideo,
                    generation,
                    Instant::now(),
                    cause,
                );
                false
            }
        }
    }

    pub(crate) fn screen_is_retired(&self) -> bool {
        self.0
            .snapshot
            .read()
            .is_ok_and(|snapshot| snapshot.activation.screen_retired)
    }

    #[cfg(any(
        test,
        all(target_os = "linux", feature = "capture-linux"),
        all(target_os = "macos", feature = "capture-macos"),
        all(windows, feature = "capture-windows")
    ))]
    pub(crate) fn take_camera_only_edges(&self) -> Vec<CameraOnlyEdge> {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        snapshot.activation.camera_only_edges.drain(..).collect()
    }

    pub(crate) fn abort_unopened_resume_probe(&self, failed_at: Instant) -> bool {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.terminal
            || !self.is_paused()
            || !snapshot.probe_running()
            || !snapshot.activation.has_failure()
            || !snapshot.clock.abort_unopened_resume_probe()
        {
            return false;
        }
        snapshot.resume_probe_at = None;
        snapshot.closed_at = Some(failed_at);
        snapshot.activation.camera_only_pending = false;
        true
    }

    /// Camera sample callbacks use this only after ResumeReady has opened the
    /// private probe. They can report the exact first sample before testing
    /// compact time, admitting that same sample to the camera encoder.
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "capture-linux"),
        all(target_os = "macos", feature = "capture-macos"),
        all(windows, feature = "capture-windows")
    ))]
    pub(crate) fn camera_only_activation_generation(&self) -> Option<u64> {
        let snapshot = self.0.snapshot.read().ok()?;
        if !snapshot.probe_running()
            || !snapshot.activation.camera_only()
            || snapshot.activation.first_picture_at.is_some()
        {
            return None;
        }
        let status = snapshot.activation.current.as_ref()?;
        (status.failure.is_none()
            && status
                .awaiting_streams
                .contains(&RecordingStream::CameraVideo))
        .then_some(status.generation)
    }

    /// The frozen compact position for a first camera-only sample being
    /// written privately before it can open the shared gate. This is a PTS
    /// anchor, never permission to publish a recording timestamp. Native
    /// writers report activation only after that sample is accepted.
    #[cfg(any(
        test,
        all(target_os = "linux", feature = "capture-linux"),
        all(target_os = "macos", feature = "capture-macos"),
        all(windows, feature = "capture-windows")
    ))]
    pub(crate) fn provisional_camera_only_compact_duration(
        &self,
        at: Instant,
    ) -> Option<std::time::Duration> {
        let snapshot = self.0.snapshot.read().ok()?;
        let probe_at = snapshot.resume_probe_at?;
        if !self.is_paused()
            || !snapshot.probe_running()
            || at < probe_at
            || !snapshot.activation.camera_only()
            || snapshot.activation.first_picture_at.is_some()
        {
            return None;
        }
        let status = snapshot.activation.current.as_ref()?;
        if status.failure.is_some()
            || !status
                .awaiting_streams
                .contains(&RecordingStream::CameraVideo)
        {
            return None;
        }
        Some(snapshot.clock.logical_elapsed_at(probe_at))
    }

    pub(crate) fn report_resume_activation_failure(
        &self,
        stream: RecordingStream,
        generation: u64,
        failed_at: Instant,
        cause: String,
    ) -> Result<(), String> {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.validate_activation(&snapshot, stream, generation, true)?;
        // A private probe is still paused until its first accepted picture.
        // Its start cannot become a recorded edge or a new Pause on failure.
        let opened_at = (!self.is_paused())
            .then_some(snapshot.last_recording_started_at)
            .flatten();
        if opened_at.is_some_and(|opened| failed_at < opened) {
            return Err("Resume activation failure precedes the capture opening.".into());
        }
        if cause.trim().is_empty() {
            return Err("Resume activation failure needs a plain explanation of the cause.".into());
        }
        snapshot
            .activation
            .current
            .as_mut()
            .expect("validated activation")
            .failure = Some(ResumeActivationFailure {
            stream,
            generation,
            failed_at,
            opened_at,
            cause,
        });
        if opened_at.is_some() {
            snapshot.closed_at = Some(failed_at);
        }
        self.0.admission.fetch_or(super::CLOSED, Ordering::SeqCst);
        Ok(())
    }
}
