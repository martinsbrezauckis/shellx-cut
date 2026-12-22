//! Recent-project discovery and open-row identity.
use super::*;

/// project.list{sort?, q?} → the recent-projects index, reconciled against the
/// managed projects dir + the filesystem (missing `.cutproj`s flagged, un-indexed
/// ones discovered). READ-ONLY discovery — the reopen itself is `project.open`.
pub(in crate::dispatch) async fn project_list(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        sort: Option<String>,
        q: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let sort = a.sort.as_deref().unwrap_or("recent");
    let managed = default_projects_dir()?;
    let projects = crate::projects_index::list(&managed, sort, a.q.as_deref())
        .map_err(crate::projects_index::refusal)?;
    // Use the index's own path normalization. The path-free project identity
    // hashes the raw canonical path, which differs from index ids on Windows.
    let current_project_id = state
        .project
        .read()
        .await
        .as_ref()
        .map(|store| crate::projects_index::id_for(&store.dir.to_string_lossy()));
    Ok(crate::projects_index::with_rebuilt_notice_for(
        VerbResult::ok(json!({ "projects": projects, "current_project_id": current_project_id })),
        &actor,
    ))
}
