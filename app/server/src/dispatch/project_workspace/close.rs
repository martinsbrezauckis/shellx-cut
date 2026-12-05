//! Close the active project after private requests and changed-source work finish.
use super::*;

/// project.close{} — save + drop the open project.
pub(crate) async fn project_close(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    #[serde(deny_unknown_fields)]
    struct Args {
        #[serde(default)]
        cancel_running_jobs: bool,
    }
    let a: Args = parse_args(args)?;
    let _transition = state.project_transition.lock().await;
    let _private_requests = state.connections.replace_project().await;
    crate::screen_record::refuse_project_transition_if_active(state, None).await?;
    let cancelled = jobs_a_project_change_would_cancel(state, a.cancel_running_jobs)?;
    let previous = take_saved_project(state).await?;
    let closed_name = previous.as_ref().map(|store| store.project.name.clone());
    if let Err(error) = state.jobs.detach_project().await {
        *state.project.write().await = previous;
        return Err(error);
    }
    *state.cache_purge_plan.lock().await = None;
    state.source_verdicts.flush_and_clear_async().await;
    // Drop temporary playback audio when the project closes.
    crate::output_paths::monitor_scratch::clear_all();
    if closed_name.is_some() {
        state.events.publish(Event::ProjectChanged {
            open: false,
            name: closed_name,
        });
    }
    Ok(VerbResult::ok(with_cancelled_jobs(
        json!({"closed": true}),
        &cancelled,
    )))
}
