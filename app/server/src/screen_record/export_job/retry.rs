//! Exact-input admission for one failed default-output recorder export.

pub(super) use super::retry_staging::retry_descriptor;
use super::retry_staging::stage_retry_inputs_async;
use super::*;

/// Admit a fresh child only after the revision and every renderer input still
/// match the failed job's persisted descriptor.
pub(crate) async fn retry_screen_record_export(
    state: &AppState,
    source_job_id: &str,
) -> Result<VerbResult, CutError> {
    let record = state.jobs.get(source_job_id).ok_or_else(|| {
        CutError::new(
            error_codes::NOT_FOUND,
            format!("no job '{source_job_id}'"),
            "the requested job id has no saved job record",
        )
        .with_suggested_action(
            "Call jobs.list, choose a failed screen_record.export job marked eligible for retry, then pass its job_id to jobs.retry.",
        )
    })?;
    if record.kind != "screen_record_export" {
        return Err(retry_conflict(
            "this job is not a screen_record.export job",
            "Call jobs.list and choose a failed screen_record.export job eligible for retry.",
        ));
    }
    let descriptor = match record.retry.and_then(|retry| retry.descriptor) {
        Some(crate::jobs::JobRetryDescriptor::ScreenRecordExport(descriptor)) => descriptor,
        _ => {
            return Err(retry_conflict(
                "this export used an explicit Save As path or predates retry support",
                "Start a new screen_record.export with the desired settings.",
            ))
        }
    };
    let (project, _edl, dir, revision) = snapshot(state).await?;
    if revision != descriptor.project_revision {
        return Err(retry_conflict(
            "the project changed since the failed export",
            "Start a new screen_record.export with the current project.",
        ));
    }
    let format = export_format_from_descriptor(&descriptor.format);
    let (source, plan, capture_audio, render_plan) =
        resolve_export_inputs(&dir, &project, &descriptor.source, &descriptor.plan)?;
    let staged = stage_retry_inputs_async(
        dir.clone(),
        revision.clone(),
        source,
        plan,
        capture_audio,
        render_plan,
        format.clone(),
    )
    .await?;
    if !staged.matches_descriptor(&descriptor) {
        return Err(retry_conflict(
            "recording source, edit plan, or capture-audio inputs changed since the failed export",
            "Start a new screen_record.export with the current recording files.",
        ));
    }
    let mut prepared = allocate_export(
        &dir,
        staged.source.clone(),
        staged.render_plan.clone(),
        staged.capture_audio.clone(),
        format,
        None,
    )?;
    prepared._retry_input_staging = Some(staged);
    let output_path = prepared.output_path.clone();
    let format_name = prepared.format.name();
    let child = admit_retry_at_revision(state, source_job_id, &dir, &revision)?;
    let job_id = child.job_id.clone();
    let retry = child.retry.as_ref().expect("retry child has projection");
    let attempt = retry.attempt;
    let root_job_id = retry.root_job_id.clone();
    spawn_export_job(state, &job_id, prepared);
    Ok(VerbResult::ok(json!({
        "job_id": job_id,
        "retry_of": source_job_id,
        "root_job_id": root_job_id,
        "attempt": attempt,
        "path": output_path,
        "format": format_name,
        "status": "queued",
    })))
}

/// Hold the project read lock while binding durable admission to the exact log
/// head that was fingerprinted. `jobs.retry` also holds `project_transition`,
/// so a project replacement cannot interleave this final check and spawn.
fn admit_retry_at_revision(
    state: &AppState,
    source_job_id: &str,
    project_dir: &Path,
    expected_revision: &str,
) -> Result<crate::jobs::JobRecord, CutError> {
    let guard = state.project.try_read().map_err(|_| {
        retry_conflict(
            "the project was busy while the export inputs were checked",
            "Wait for the current project change to finish, then call jobs.retry again.",
        )
    })?;
    let store = guard.as_ref().ok_or_else(|| {
        retry_conflict(
            "no project is open for this retry",
            "Open the project used for the export, then call jobs.retry again.",
        )
    })?;
    let operations = store.log.read_all()?;
    let current_revision = operations
        .last()
        .map(|operation| operation.op_id.as_str())
        .unwrap_or("op_000000");
    if store.dir != project_dir || current_revision != expected_revision {
        return Err(retry_conflict(
            "the project changed while the export inputs were checked",
            "Start a new screen_record.export with the current project.",
        ));
    }
    state.jobs.admit_retry(source_job_id)
}

fn export_format_from_descriptor(
    format: &crate::jobs::ScreenRecordExportRetryFormat,
) -> ExportFormat {
    match format {
        crate::jobs::ScreenRecordExportRetryFormat::Mp4 => ExportFormat::Mp4,
        crate::jobs::ScreenRecordExportRetryFormat::Gif { fps, width } => ExportFormat::Gif {
            fps: *fps,
            width: *width,
        },
    }
}

fn retry_conflict(cause: impl Into<String>, action: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "screen-record export retry is not safe to admit",
        cause.into(),
    )
    .with_suggested_action(action)
}
