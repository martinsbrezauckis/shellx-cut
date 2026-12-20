use super::*;

/// project.rename{name} — change the project's display name (label). Logged as a
/// non-timeline op (store.rename commits it) so it survives reopen/revert. The
/// .cutproj directory is not renamed. Returns {name}.
pub(in crate::dispatch) async fn project_rename(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        name: String,
    }
    let a: Args = parse_args(args.clone())?;
    let rationale = args
        .get("rationale")
        .and_then(|r| r.as_str())
        .map(String::from);
    let mut guard = state.project.write().await;
    crate::request_control::origin::ensure_current_origin(guard.as_ref())?;
    let store = guard.as_mut().ok_or_else(no_project)?;
    let op = guard_call("project.rename", || store.rename(&a.name, actor, rationale))?;
    let op_id = op.op_id.clone();
    let name = store.project.name.clone();
    // Keep the global index's display name in sync (the .cutproj dir is unchanged).
    let index_warning = match crate::projects_index::note_renamed(
        &store.dir.to_string_lossy(),
        &name,
    ) {
        Ok(true) => None,
        Ok(false) => Some(cut_core::VerbWarning {
            code: "projects_index_stale".into(),
            message:
                "Your project was renamed, but the recent project list may still show its old name."
                    .into(),
            detail: serde_json::Map::from_iter([(
                "suggested_action".into(),
                json!("Reopen the project to refresh its name in the recent project list."),
            )]),
        }),
        Err(error) => {
            let mut warning = post_open_warning(
                "projects_index_unavailable",
                crate::projects_index::refusal(error),
            );
            warning.message =
                "Your project was renamed, but the recent project list could not be updated."
                    .into();
            warning.detail.insert(
                "suggested_action".into(),
                json!("Reopen the project after the project list is writable to refresh its name."),
            );
            Some(warning)
        }
    };
    state.events.publish(Event::OpApplied { op });
    Ok(
        VerbResult::ok_with_ops(json!({ "name": name }), vec![op_id])
            .with_warnings(index_warning.into_iter().collect()),
    )
}
