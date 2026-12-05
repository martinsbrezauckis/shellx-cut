//! Screen retirement is committed only after the camera owns the next frame.

use super::*;

impl PauseStreamCoordinator {
    /// Resume with camera as the first new picture. Screen and input remain
    /// sealed at the existing Pause cut until the camera admits that frame.
    pub fn request_camera_only_resume_at(&mut self, at: Instant) -> BoundaryRequestResult {
        if !self.streams.contains(RecordingStream::CameraVideo) {
            return BoundaryRequestResult::Ignored {
                phase: self.phase(),
                reason: crate::SessionTransitionIgnored::NotReady,
            };
        }
        self.request_boundary_at(StreamBoundaryKind::Resume, at, None, true)
    }

    /// Commit stream membership after the first camera-only picture opened
    /// the gate. A pre-open refusal keeps screen/input for explicit retry.
    pub fn retire_screen_after_camera_only(&mut self, generation: u64) -> bool {
        if self.latest_generation != generation
            || self.pending.is_some()
            || self.phase() != SessionPhase::Recording
            || !self.gate.screen_is_retired()
        {
            return false;
        }
        self.streams.remove(RecordingStream::InputEvents);
        self.streams.remove(RecordingStream::ScreenVideo)
    }
}
