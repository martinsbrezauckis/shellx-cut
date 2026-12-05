//! Ordered camera-run handoff after the native owner reaches terminal Stop.

use super::*;
use record_core::CameraArtifact;

impl CameraRuntime {
    /// The shared screen Stop owner must pass the exact capture id. It receives
    /// one sealed independent artifact, or NoMedia, and the adapter is returned
    /// to the registry for a later explicit request. A failed Stop is terminal
    /// for this session and is never retried implicitly.
    pub(crate) fn stop_for_screen_owner(
        &mut self,
        capture_id: &str,
        terminal_state: CameraTerminalState,
    ) -> Result<CameraStopResult> {
        let (completed, final_run) = self.stop_with_completed_runs(capture_id, terminal_state)?;
        if !completed.is_empty() {
            return Err(invalid_runtime(
                "camera recording has paused runs; use the ordered run handoff",
            )
            .with_action(
                "Finish the camera through the ordered run handoff and retain its original files.",
            ));
        }
        Ok(final_run)
    }

    /// Return all sealed camera files in capture order. A Stop while paused
    /// still yields closed prefixes when the active writer has no new media.
    pub(crate) fn stop_for_screen_owner_runs(
        &mut self,
        capture_id: &str,
        terminal_state: CameraTerminalState,
    ) -> Result<Vec<CameraArtifact>> {
        let (mut completed, final_run) =
            self.stop_with_completed_runs(capture_id, terminal_state)?;
        if let CameraStopResult::Sealed(evidence) = final_run {
            completed.push(evidence.artifact().clone());
        }
        Ok(completed)
    }

    pub(super) fn stop_with_completed_runs(
        &mut self,
        capture_id: &str,
        terminal_state: CameraTerminalState,
    ) -> Result<(Vec<CameraArtifact>, CameraStopResult)> {
        let Some(mut active) = self.active.take() else {
            if self.closed_runs.is_empty() {
                return Err(invalid_runtime(
                    "camera Stop arrived without an active camera session",
                ));
            }
            if self
                .closed_runs
                .iter()
                .any(|run| run.capture_id != capture_id)
            {
                return Err(invalid_runtime(
                    "camera Stop capture id does not own the closed runs",
                ));
            }
            return Ok((
                std::mem::take(&mut self.closed_runs),
                CameraStopResult::NoMedia,
            ));
        };
        if let Err(error) = ensure_capture_owner(&active.request, capture_id) {
            self.active = Some(active);
            return Err(error);
        }
        if let Err(error) = active.session.stop(terminal_state) {
            self.adapter = Some(active.session.into_backend());
            return Err(error);
        }
        let terminal_state = active
            .session
            .backend
            .as_ref()
            .expect("stopped camera retains backend")
            .terminal_state(terminal_state);
        let (mut adapter, evidence) = active.session.finish();
        let mut completed = self.closed_runs.clone();
        completed.extend(adapter.take_completed_runs());
        self.adapter = Some(adapter);
        let final_run = match evidence? {
            None => CameraStopResult::NoMedia,
            Some(evidence) => CameraStopResult::Sealed(evidence),
        };
        if matches!(&final_run, CameraStopResult::NoMedia) {
            if let Some(last) = completed.last_mut() {
                last.terminal_state = terminal_state;
            }
        }
        if completed.len() + usize::from(matches!(&final_run, CameraStopResult::Sealed(_))) > 16 {
            return Err(
                invalid_runtime("camera recording has more than 16 runs").with_action(
                    "Keep the original camera files and recover this take before starting another.",
                ),
            );
        }
        let mut last_end = None;
        for artifact in &completed {
            artifact.validate()?;
            if artifact.capture_id != capture_id
                || last_end.is_some_and(|end| artifact.clock.first_frame_offset_ms < end)
            {
                return Err(invalid_runtime(
                    "camera runs do not belong to this take in capture order",
                ).with_action("Keep the original camera files and recover the take; do not combine files from another recording."));
            }
            last_end = Some(artifact.clock.end_frame_offset_ms);
        }
        if let CameraStopResult::Sealed(evidence) = &final_run {
            let artifact = evidence.artifact();
            if last_end.is_some_and(|end| artifact.clock.first_frame_offset_ms < end) {
                return Err(invalid_runtime("final camera run overlaps a closed prefix")
                    .with_action("Keep the original camera files and recover this take without changing their timing."));
            }
        }
        self.closed_runs.clear();
        Ok((completed, final_run))
    }
}
