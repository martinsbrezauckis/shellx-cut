//! The finished-file Sound check always measures the exported bytes.

use crate::jobs::JobCancellation;
use cut_core::{CheckResult, Edl, Project};
use serde_json::json;
use std::path::Path;

pub(super) fn record(
    checks: &mut Vec<CheckResult>,
    path: &Path,
    project: &Project,
    edl: &Edl,
    cancellation: JobCancellation,
    profile: Option<cut_perception::FootageProfile>,
) -> Option<cut_core::CutError> {
    let control = crate::dispatch::owned_job_process_control(cancellation);
    let measured = cut_perception::measure_sound_in_export_owned(path, project, edl, &control);
    let measurement_error = measured.as_ref().err().cloned();
    let check = measured.unwrap_or_else(|error| CheckResult {
        name: "silent_output".into(),
        pass: false,
        details: json!({
            "status": "unmeasured",
            "measured": false,
            "reason": error.message,
            "suggested_action": error.suggested_action,
            "runtime_error": error,
        }),
        evidence: json!({"measured_file": false}),
    });
    let check = cut_perception::apply_sound_profile(check, profile);
    if let Some(row) = checks.iter_mut().find(|row| row.name == check.name) {
        *row = check;
    } else {
        checks.push(check);
    }
    measurement_error
}
