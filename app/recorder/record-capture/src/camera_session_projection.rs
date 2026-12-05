//! Camera media evidence after native writer finalization.

use super::*;

impl<B: CameraSessionBackend> CameraSession<B> {
    pub(super) fn evidence(&self) -> Result<Option<CameraSessionEvidence>> {
        let (terminal_state, seal) = match &self.stop_state {
            CameraStopState::Live => {
                return Err(invalid("camera session must stop before sealing"));
            }
            CameraStopState::Stopped {
                terminal_state: _,
                outcome: CameraStopOutcome::NoMedia,
            } => return Ok(None),
            CameraStopState::Stopped {
                terminal_state,
                outcome: CameraStopOutcome::Sealed(seal),
            } => (*terminal_state, seal),
            CameraStopState::Failed(error) => return Err(error.clone()),
        };
        let frame_range = self.frame_range()?;
        let artifact = CameraArtifact::new(
            self.request.capture_id.clone(),
            seal.artifact_id().to_owned(),
            seal.video().to_owned(),
            frame_range,
            seal.media().clone(),
            terminal_state,
        )?;
        Ok(Some(CameraSessionEvidence {
            artifact,
            bytes: seal.bytes(),
        }))
    }

    pub(super) fn frame_range(&self) -> Result<CameraClockRange> {
        let first_frame_offset_ms = self
            .first_frame_offset_ms
            .ok_or_else(|| invalid("camera session has no observed first frame"))?;
        let end_frame_offset_ms = self
            .last_frame_end_offset_ms
            .ok_or_else(|| invalid("camera session has no observed final frame"))?;
        if end_frame_offset_ms <= first_frame_offset_ms {
            return Err(invalid(
                "camera session needs a non-empty measured frame interval before sealing",
            ));
        }
        Ok(CameraClockRange {
            first_frame_offset_ms,
            end_frame_offset_ms,
        })
    }

    /// The finalizer's native adapter proves its own exact sample-time contract.
    /// This shared session boundary compares only the deterministic millisecond
    /// floor projection carried by `CameraMediaFacts` and `CaptureClock`.
    pub(super) fn ensure_duration_projection_matches_observed_clock(
        &self,
        seal: &CameraMediaSeal,
    ) -> Result<()> {
        let range = self.frame_range()?;
        let observed_duration_ms = range
            .end_frame_offset_ms
            .checked_sub(range.first_frame_offset_ms)
            .ok_or_else(|| invalid("camera session observed frame range underflowed"))?;
        if seal.media().duration_ms != observed_duration_ms {
            return Err(invalid(
                "finalized camera duration projection does not match the observed CaptureClock interval",
            ));
        }
        Ok(())
    }
}
