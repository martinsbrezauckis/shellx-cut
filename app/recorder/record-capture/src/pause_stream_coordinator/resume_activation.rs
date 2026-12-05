use super::*;
use crate::ResumeActivationPause;

impl PauseStreamCoordinator {
    /// Register an opted-in actual PauseHandle while admitting it to the same
    /// server registry, before the first boundary. No stream is inferred ready.
    pub fn register_resume_activation(&mut self, stream: RecordingStream) -> Result<(), String> {
        if self.latest_generation != 0
            || !self.streams.contains(stream)
            || self.phase().is_terminal()
        {
            return Err(
                "Resume activation must name a selected stream before the first boundary.".into(),
            );
        }
        self.gate.register_resume_activation(stream)
    }

    /// Consume an admitted post-open failure as a REAL new Pause. The gate is
    /// already closed. A probe that never became active adds no recorded time. The caller must send this boundary
    /// at failure.failed_at to ALL registered handles and await their real seals.
    ///
    /// None means no new Pause was issued: failure absent, already being sealed,
    /// superseded, or terminal Stop. A concurrent user Pause may already own the
    /// barrier; its real replies still must settle before returning the refusal.
    pub fn pause_after_resume_activation_failure(
        &mut self,
    ) -> Result<Option<ResumeActivationPause>, String> {
        if self.gate.is_terminal() {
            return Ok(None);
        }
        let Some(failure) = self.gate.resume_activation_status().and_then(|s| s.failure) else {
            return Ok(None);
        };
        if self.latest_generation != failure.generation {
            return Ok(None);
        }
        if failure.opened_at.is_none() {
            if self.phase() == SessionPhase::Resuming {
                self.cancel_resume_at(failure.failed_at);
            } else if self.phase() == SessionPhase::Recording {
                if !self.gate.abort_unopened_resume_probe(failure.failed_at) {
                    return Err("The failed private Resume probe could not return to Pause.".into());
                }
                self.pending = None;
                self.last_resume_refusal = Some(StreamRefusal {
                    stream: failure.stream,
                    generation: failure.generation,
                });
            }
            return Ok(None);
        }
        if self.phase() != SessionPhase::Recording {
            return Ok(None);
        }
        match self.request_pause_at(failure.failed_at) {
            BoundaryRequestResult::Issued(boundary) => {
                Ok(Some(ResumeActivationPause { failure, boundary }))
            }
            _ => Err(
                "The failed resume could not issue its pause boundary. Capture remains closed."
                    .into(),
            ),
        }
    }
}
