use super::*;

pub(super) fn generation_rejection(expected: u64, received: u64) -> AcknowledgementRejection {
    if received <= expected {
        AcknowledgementRejection::StaleGeneration { expected, received }
    } else {
        AcknowledgementRejection::FutureGeneration { expected, received }
    }
}

pub(super) fn ignored_request(result: SessionTransitionResult) -> BoundaryRequestResult {
    match result {
        SessionTransitionResult::Ignored { phase, reason } => {
            BoundaryRequestResult::Ignored { phase, reason }
        }
        SessionTransitionResult::Applied { .. } => {
            unreachable!("request precondition prevents an already-applicable transition")
        }
    }
}

pub(super) fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

impl Clone for PauseStreamCoordinator {
    fn clone(&self) -> Self {
        Self {
            streams: self.streams.clone(),
            gate: self.gate.independent_copy(),
            latest_generation: self.latest_generation,
            pending: self.pending.clone(),
            last_resume_refusal: self.last_resume_refusal,
        }
    }
}

impl PauseStreamCoordinator {
    pub(super) fn awaiting_streams(&self, pending: &PendingBoundary) -> Vec<RecordingStream> {
        pending
            .boundary
            .streams()
            .iter()
            .copied()
            .filter(|stream| !pending.acknowledged.contains(stream))
            .collect()
    }

    pub(super) fn no_pending_rejection(&self, received: u64) -> AcknowledgementRejection {
        if self.latest_generation == 0 {
            AcknowledgementRejection::NoBoundary { received }
        } else {
            generation_rejection(self.latest_generation, received)
        }
    }

    pub(super) fn record_acknowledgement(
        &mut self,
        stream: RecordingStream,
        generation: u64,
    ) -> Result<bool, AcknowledgementRejection> {
        let pending = self
            .pending
            .as_mut()
            .expect("pending boundary checked before recording acknowledgement");
        if !pending.boundary.streams().contains(&stream) {
            return Err(AcknowledgementRejection::UnknownStream { stream });
        }
        if !pending.acknowledged.insert(stream) {
            return Err(AcknowledgementRejection::DuplicateStream { stream, generation });
        }
        Ok(pending.acknowledged.len() == pending.boundary.streams().len())
    }
}
