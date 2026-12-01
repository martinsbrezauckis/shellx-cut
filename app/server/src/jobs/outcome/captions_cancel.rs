//! Person-facing cancellation record for the staged captions setup.
use super::{JobManager, JobOutcome, JobOutcomeReason};
use cut_core::CutError;

impl JobManager {
    pub(super) fn cancel_captions_setup(&self, job_id: &str) -> bool {
        if !self
            .get(job_id)
            .is_some_and(|job| job.kind == "setup_perception")
        {
            return false;
        }
        // A rescan may have observed the staged replacement before the
        // cancelled job's guard restored the previous runtime.
        if let Some(doctor) = &self.doctor {
            doctor.invalidate();
        }
        let message = "The previous captions tools were not confirmed to run.";
        self.terminate_with_result(
            job_id,
            JobOutcome::Cancelled,
            JobOutcomeReason::UserCancelled,
            CutError::new(
                "job_cancelled",
                format!("Captions setup was canceled. {message}"),
                "the active background task was stopped",
            )
            .with_suggested_action("Start the job again if its work is still needed."),
            "canceled",
            serde_json::json!({"preservation_message": message}),
        );
        true
    }
}
