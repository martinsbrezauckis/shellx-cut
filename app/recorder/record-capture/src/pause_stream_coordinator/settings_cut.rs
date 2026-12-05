//! Changes applied by the current confirmed Resume attempt.

use super::*;

impl PauseStreamCoordinator {
    /// Admit a newly prepared audio owner for this take while the cut is
    /// sealed. The server must first own the live worker and install its
    /// pause handle under the same take lock; no unbacked stream is admitted.
    pub fn register_paused_audio_stream(&mut self, stream: RecordingStream) -> bool {
        self.phase() == SessionPhase::Paused
            && self.pending.is_none()
            && !self.gate.is_terminal()
            && self.streams.insert_audio(stream)
    }

    /// Called only after the active generation has physically sealed the
    /// CameraVideo writer and the gate has admitted its first new picture.
    pub fn retire_resumed_camera(&mut self, generation: u64) -> bool {
        if self.phase() != SessionPhase::Recording
            || self.pending.is_some()
            || self.latest_generation != generation
            || self.gate.is_paused()
        {
            return false;
        }
        self.streams
            .remove(record_recovery::RecordingStream::CameraVideo)
    }

    /// The failed optional writer is closed and no in-flight edge may still
    /// be waiting for its acknowledgement.
    pub fn retire_failed_camera(&mut self) -> bool {
        self.pending.is_none()
            && matches!(
                self.phase(),
                SessionPhase::Preparing | SessionPhase::Recording | SessionPhase::Paused
            )
            && self.streams.contains(RecordingStream::ScreenVideo)
            && self.streams.remove(RecordingStream::CameraVideo)
    }

    /// Stage the admitted audio routes before issuing the next Resume.
    /// The caller serializes this with the boundary request and preserves the
    /// previous choice if source admission fails.
    pub fn stage_resume_audio(&self, microphone: bool, system: bool) -> bool {
        self.phase() == SessionPhase::Paused
            && self.pending.is_none()
            && (!microphone
                || self
                    .streams
                    .contains(record_recovery::RecordingStream::MicrophoneAudio))
            && (!system
                || self
                    .streams
                    .contains(record_recovery::RecordingStream::SystemAudio))
            && self.gate.install_paused_audio(microphone, system)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_camera_retires_after_the_current_edge_and_keeps_screen_and_sound() {
        let mut coordinator = PauseStreamCoordinator::new(
            SelectedCaptureStreams::new(false, true, true, false),
            None,
        );
        assert!(coordinator.start().changed());
        let BoundaryRequestResult::Issued(pause) = coordinator.request_pause_at(Instant::now())
        else {
            panic!("expected pause");
        };
        assert!(!coordinator.retire_failed_camera());
        for stream in pause.streams() {
            coordinator.acknowledge(StreamAcknowledgement::PauseSealed {
                stream: *stream,
                generation: pause.generation,
            });
        }
        assert!(coordinator.retire_failed_camera());
        assert_eq!(
            coordinator.selected_streams().streams(),
            &[RecordingStream::ScreenVideo, RecordingStream::SystemAudio],
        );
        let BoundaryRequestResult::Issued(resume) = coordinator.request_resume_at(Instant::now())
        else {
            panic!("expected resume");
        };
        assert!(!resume.streams().contains(&RecordingStream::CameraVideo));
    }

    #[test]
    fn late_sound_is_registered_only_while_paused_and_joins_the_next_resume() {
        let mut coordinator =
            PauseStreamCoordinator::new(SelectedCaptureStreams::screen_only(), None);
        assert!(!coordinator.register_paused_audio_stream(RecordingStream::MicrophoneAudio));
        assert!(coordinator.start().changed());
        let pause = match coordinator.request_pause_at(Instant::now()) {
            BoundaryRequestResult::Issued(boundary) => boundary,
            other => panic!("expected pause: {other:?}"),
        };
        assert_eq!(
            coordinator.acknowledge(StreamAcknowledgement::PauseSealed {
                stream: RecordingStream::ScreenVideo,
                generation: pause.generation,
            }),
            AcknowledgementResult::Accepted {
                phase: SessionPhase::Paused,
                completed_boundary: true
            }
        );
        assert!(coordinator.register_paused_audio_stream(RecordingStream::MicrophoneAudio));
        assert!(coordinator.register_paused_audio_stream(RecordingStream::SystemAudio));
        assert!(!coordinator.register_paused_audio_stream(RecordingStream::MicrophoneAudio));
        assert!(coordinator.stage_resume_audio(true, true));
        let resume = match coordinator.request_resume_at(Instant::now()) {
            BoundaryRequestResult::Issued(boundary) => boundary,
            other => panic!("expected resume: {other:?}"),
        };
        assert_eq!(
            resume.streams(),
            &[
                RecordingStream::ScreenVideo,
                RecordingStream::MicrophoneAudio,
                RecordingStream::SystemAudio,
            ]
        );
        assert!(!coordinator.register_paused_audio_stream(RecordingStream::MicrophoneAudio));
    }
}
