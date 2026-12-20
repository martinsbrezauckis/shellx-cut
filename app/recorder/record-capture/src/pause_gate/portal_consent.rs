use super::*;

impl Snapshot {
    pub(super) fn clear_portal_consent(&mut self) {
        self.portal_consent_generation = None;
        self.portal_consent_approved_at = None;
    }
}

impl PauseGate {
    /// Only a live Linux Resume awaiting the person's ScreenCast choice may
    /// outlive the ordinary stream acknowledgement deadline.
    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    pub(crate) fn begin_portal_consent(&self, generation: u64) -> bool {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.terminal
            || snapshot.clock.phase() != SessionPhase::Resuming
            || snapshot
                .activation
                .current
                .as_ref()
                .is_none_or(|status| status.generation != generation || status.failure.is_some())
        {
            return false;
        }
        snapshot.portal_consent_generation = Some(generation);
        snapshot.portal_consent_approved_at = None;
        true
    }

    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    pub(crate) fn end_portal_consent(&self, generation: u64, approved: bool) {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.portal_consent_generation == Some(generation) {
            snapshot.portal_consent_generation = None;
            if approved
                && !snapshot.terminal
                && snapshot.clock.phase() == SessionPhase::Resuming
                && snapshot.activation.current.as_ref().is_some_and(|status| {
                    status.generation == generation && status.failure.is_none()
                })
            {
                snapshot.portal_consent_approved_at = Some((generation, Instant::now()));
            }
        }
    }

    /// A client may keep waiting while the native portal is displaying its
    /// consent picker. Stop, timeout cancellation and a newer Resume hide it.
    pub fn portal_consent_pending(&self, generation: u64) -> bool {
        let snapshot = self
            .0
            .snapshot
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !snapshot.terminal
            && snapshot.clock.phase() == SessionPhase::Resuming
            && snapshot.portal_consent_generation == Some(generation)
            && snapshot
                .activation
                .current
                .as_ref()
                .is_some_and(|status| status.generation == generation && status.failure.is_none())
    }

    /// Once the person approved a replacement, leave a full stream activation
    /// interval even when approval arrived just before the ordinary deadline.
    pub fn portal_consent_approved_at(&self, generation: u64) -> Option<Instant> {
        let snapshot = self
            .0
            .snapshot
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.terminal
            || snapshot.clock.phase() != SessionPhase::Resuming
            || snapshot
                .activation
                .current
                .as_ref()
                .is_none_or(|status| status.generation != generation || status.failure.is_some())
        {
            return None;
        }
        snapshot
            .portal_consent_approved_at
            .and_then(|(approved_generation, at)| (approved_generation == generation).then_some(at))
    }
}

#[cfg(all(test, target_os = "linux", feature = "capture-linux"))]
mod tests {
    use super::*;
    use crate::{
        BoundaryRequestResult, PauseStreamCoordinator, RecordingStream, SelectedCaptureStreams,
        StreamAcknowledgement,
    };

    #[test]
    fn consent_requires_current_resume_and_approval_does_not_survive_stop() {
        let mut coordinator =
            PauseStreamCoordinator::new(SelectedCaptureStreams::screen_only(), None);
        let origin = Instant::now();
        assert!(coordinator.start_at(origin).changed());
        coordinator
            .register_resume_activation(RecordingStream::ScreenVideo)
            .unwrap();
        let BoundaryRequestResult::Issued(pause) =
            coordinator.request_pause_at(origin + Duration::from_millis(1))
        else {
            panic!("pause boundary not issued");
        };
        coordinator.acknowledge_at(
            StreamAcknowledgement::PauseSealed {
                stream: RecordingStream::ScreenVideo,
                generation: pause.generation,
            },
            origin + Duration::from_millis(2),
        );
        let BoundaryRequestResult::Issued(resume) =
            coordinator.request_resume_at(origin + Duration::from_millis(3))
        else {
            panic!("resume boundary not issued");
        };
        let gate = coordinator.pause_gate();
        assert!(!gate.begin_portal_consent(pause.generation));
        assert!(gate.begin_portal_consent(resume.generation));
        assert!(gate.portal_consent_pending(resume.generation));
        gate.end_portal_consent(resume.generation, true);
        assert!(!gate.portal_consent_pending(resume.generation));
        assert!(gate.portal_consent_approved_at(resume.generation).is_some());
        assert!(coordinator.cancel_resume_at(origin + Duration::from_millis(4)));
        assert!(gate.portal_consent_approved_at(resume.generation).is_none());
        let BoundaryRequestResult::Issued(retry) =
            coordinator.request_resume_at(origin + Duration::from_millis(5))
        else {
            panic!("retry boundary not issued");
        };
        assert!(gate.begin_portal_consent(retry.generation));
        gate.end_portal_consent(resume.generation, true);
        assert!(gate.portal_consent_pending(retry.generation));
        gate.end_portal_consent(retry.generation, true);
        assert!(gate.portal_consent_approved_at(retry.generation).is_some());
        gate.closer().close_terminal_at(Instant::now());
        assert!(gate.portal_consent_approved_at(retry.generation).is_none());
        assert!(!gate.begin_portal_consent(retry.generation));
    }
}
