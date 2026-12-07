use super::*;

// ---------------------------------------------------------------------------
// jobs.* handlers (the background-job contract)
// ---------------------------------------------------------------------------

/// jobs.status{job_id,expected_origin_path_sha256?} — job record lookup.
pub(super) async fn jobs_status(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        job_id: String,
        expected_origin_path_sha256: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let _transition = if a.expected_origin_path_sha256.is_some() {
        Some(state.project_transition.lock().await)
    } else {
        None
    };
    crate::project_origin::admit(state, a.expected_origin_path_sha256.as_deref()).await?;
    match state.jobs.get(&a.job_id) {
        Some(rec) => Ok(VerbResult::ok(public_job_value(rec)?)),
        None => Err(CutError::new(
            error_codes::NOT_FOUND,
            format!("no job '{}'", a.job_id),
            "the job id is absent from this run's job list",
        )
        .with_suggested_action("Check the job list to see all jobs from this session.")),
    }
}

/// jobs.list{} — every job record of this server run, newest first.
pub(super) async fn jobs_list(state: &AppState) -> Result<VerbResult, CutError> {
    let mut jobs = state.jobs.list();
    jobs.sort_by(|a, b| b.created_ts.cmp(&a.created_ts));
    let jobs = jobs
        .into_iter()
        .map(public_job_value)
        .collect::<Result<Vec<_>, CutError>>()?;
    Ok(VerbResult::ok(json!({
        "jobs": jobs,
        "persistence_notices": state.jobs.persistence_notices(),
    })))
}

/// `retry.descriptor` is an engine-only persisted recipe. API clients receive
/// eligibility and lineage, never project input paths or content fingerprints.
fn public_job_value(record: crate::jobs::JobRecord) -> Result<Value, CutError> {
    let mut value = serde_json::to_value(record)?;
    if let Some(retry) = value.get_mut("retry").and_then(Value::as_object_mut) {
        retry.remove("descriptor");
    }
    Ok(value)
}

/// jobs.cancel{job_id,expected_origin_path_sha256?} — abort an active task.
pub(super) async fn jobs_cancel(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        job_id: String,
        expected_origin_path_sha256: Option<String>,
    }
    let a: Args = parse_args(args)?;
    // Project activation holds the same transition gate through JobManager
    // detach/attach. Do not hold project.read across abort: workers may need it
    // while cancellation waits for them to drain.
    let _transition = if a.expected_origin_path_sha256.is_some() {
        Some(state.project_transition.lock().await)
    } else {
        None
    };
    crate::project_origin::admit(state, a.expected_origin_path_sha256.as_deref()).await?;
    let record = match state.jobs.get(&a.job_id) {
        Some(record) => record,
        None => {
            return Err(CutError::new(
                error_codes::NOT_FOUND,
                format!("no job '{}'", a.job_id),
                "the requested job is not in the current job list",
            )
            .with_suggested_action("Check the job list for an active job and try again."));
        }
    };
    if record.kind == "screen_record_stop"
        && matches!(
            record.state,
            crate::jobs::JobState::Queued | crate::jobs::JobState::Running
        )
    {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "the recording is still saving",
            "stopping this job would interrupt the only finalizer for the recording",
        )
        .with_suggested_action("wait for the recording save job to finish"));
    }
    let cancelled = if record.kind == "render_queue" {
        state.jobs.abort_render_queue(&a.job_id).await?
    } else {
        state.jobs.abort(&a.job_id).await?
    };
    if !cancelled {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!("job '{}' is not active", a.job_id),
            "this job has already finished or belongs to another server run",
        )
        .with_suggested_action(
            "Check the job's status in the job list to see whether it already finished.",
        ));
    }
    if let Some(result) = state
        .jobs
        .get(&a.job_id)
        .and_then(|job| cancellation_recovery_result(&job))
    {
        return Ok(VerbResult::ok(result));
    }
    Ok(VerbResult::ok(json!({
        "job_id": a.job_id,
        "cancelled": true,
    })))
}

fn cancellation_recovery_result(job: &crate::jobs::JobRecord) -> Option<Value> {
    if job.kind != "setup_perception"
        || !job.error.as_ref().is_some_and(|error| {
            matches!(
                error.code.as_str(),
                "captions_restore_failed" | "captions_save_failed"
            )
        })
    {
        return None;
    }
    let recovery_failed = job
        .error
        .as_ref()
        .is_some_and(|error| error.code == "captions_restore_failed");
    Some(json!({
        "job_id": job.job_id,
        "cancelled": false,
        "job_failed": true,
        "recovery_failed": recovery_failed,
        "message": "Cancellation did not complete cleanly. Check the failed job for captions recovery details.",
    }))
}

/// jobs.retry{job_id} — replay exactly one engine-owned safe descriptor.
pub(super) async fn jobs_retry(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        job_id: String,
    }
    let a: Args = parse_args(args)?;
    // Keep project replacement from interleaving the source lookup,
    // owner-specific revalidation, durable admission, and worker spawn.
    let _transition = state.project_transition.lock().await;
    let record = state.jobs.retry_candidate(&a.job_id)?;
    match record.kind.as_str() {
        "screen_record_export" => crate::screen_record::retry_screen_record_export(state, &a.job_id).await,
        "verify-rerun" => crate::dispatch::verify_handlers::retry_verify_rerun(state, &a.job_id).await,
        _ => Err(CutError::new(
            error_codes::CONFLICT,
            format!("job '{}' has no retry implementation", a.job_id),
            "this job kind has no saved retry instructions",
        ).with_suggested_action("Choose an eligible failed recording export or output check from the job list, then retry it.")),
    }
}

#[cfg(test)]
mod tests {
    use super::public_job_value;
    use crate::events::EventBus;
    use crate::jobs::{
        JobManager, JobRetry, ScreenRecordExportRetryDescriptor, ScreenRecordExportRetryFormat,
    };

    #[test]
    fn failed_captions_recovery_is_not_a_clean_cancel_response() {
        let jobs = JobManager::new(EventBus::new());
        let job = jobs.create("setup_perception");
        assert!(super::cancellation_recovery_result(&job).is_none());
        jobs.fail_with_result(
            &job.job_id,
            cut_core::CutError::new("captions_restore_failed", "restore failed", "fixture"),
            serde_json::json!({"recovery_path":"previous"}),
        );
        let reply = super::cancellation_recovery_result(&jobs.get(&job.job_id).unwrap()).unwrap();
        assert_eq!(reply["job_id"], job.job_id);
        assert_eq!(reply["cancelled"], false);
        assert_eq!(reply["job_failed"], true);
        assert_eq!(reply["recovery_failed"], true);
        assert!(reply["message"].as_str().unwrap().contains("job"));
        let save_job = jobs.create("setup_perception");
        jobs.fail_with_result(
            &save_job.job_id,
            cut_core::CutError::new("captions_save_failed", "save failed", "fixture"),
            serde_json::json!({"recovery_path":"live"}),
        );
        let save_reply =
            super::cancellation_recovery_result(&jobs.get(&save_job.job_id).unwrap()).unwrap();
        assert_eq!(save_reply["cancelled"], false);
        assert_eq!(save_reply["job_failed"], true);
        assert_eq!(save_reply["recovery_failed"], false);
    }

    #[test]
    fn status_projection_keeps_retry_recipe_engine_private() {
        let jobs = JobManager::new(EventBus::new());
        let record = jobs.create_with_retry(
            "screen_record_export",
            Some(JobRetry::screen_record_export(
                ScreenRecordExportRetryDescriptor {
                    project_revision: "op_000001".into(),
                    source: "cache/screen_record/capture/source.mp4".into(),
                    plan: "plans/edit.json".into(),
                    format: ScreenRecordExportRetryFormat::Mp4,
                    inputs: Vec::new(),
                    system_audio_offset_ms: 0,
                },
            )),
        );
        let value = public_job_value(record).unwrap();
        let retry = value["retry"].as_object().unwrap();
        assert!(retry.contains_key("eligible"));
        assert!(!retry.contains_key("descriptor"));
    }

    #[tokio::test]
    async fn job_handler_refusals_use_plain_next_steps_without_command_names() {
        let state = crate::state::AppState::new();
        let err1 = super::jobs_status(&state, serde_json::json!({"job_id": "missing"}))
            .await
            .unwrap_err();
        let err2 = super::jobs_cancel(&state, serde_json::json!({"job_id": "missing"}))
            .await
            .unwrap_err();
        let done = state.jobs.create("render");
        state.jobs.finish(&done.job_id, serde_json::json!({}));
        let err3 = super::jobs_cancel(&state, serde_json::json!({"job_id": done.job_id}))
            .await
            .unwrap_err();
        for error in [err1, err2, err3] {
            let action = error.suggested_action.unwrap_or_default();
            for cmd in ["jobs.list", "jobs.status", "jobs.cancel", "jobs.retry"] {
                assert!(!action.contains(cmd), "refusal named {cmd}: {action}");
            }
        }
    }
}
