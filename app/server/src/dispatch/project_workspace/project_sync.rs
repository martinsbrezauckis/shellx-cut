//! Bounded revision-aware project state and operation-log synchronization.

use super::*;

pub(super) const DEFAULT_SYNC_LIMIT: usize = 128;
pub(super) const MAX_SYNC_LIMIT: usize = 512;
pub(super) const MAX_SYNC_BYTES: usize = 512 * 1024;

#[derive(serde::Deserialize, Default)]
struct OpsArgs {
    since: Option<String>,
    cursor: Option<String>,
    limit: Option<usize>,
}

#[derive(serde::Deserialize, Default)]
struct StateArgs {
    since_revision: Option<String>,
    limit: Option<usize>,
}

fn bounded_limit(limit: Option<usize>) -> Result<usize, CutError> {
    let limit = limit.unwrap_or(DEFAULT_SYNC_LIMIT);
    if (1..=MAX_SYNC_LIMIT).contains(&limit) {
        Ok(limit)
    } else {
        Err(CutError::new(
            error_codes::INVALID_ARGS,
            "Project history page size is outside the supported range",
            format!("the requested limit is {limit}"),
        )
        .with_suggested_action(format!(
            "Pass a limit from 1 through {MAX_SYNC_LIMIT}, then request the page again."
        )))
    }
}

pub(super) async fn project_ops(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    let args: OpsArgs = parse_args(args)?;
    if args.since.is_some() && args.cursor.is_some() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "project.ops accepts either since or cursor, not both",
            "both since and cursor were supplied in one request",
        )
        .with_suggested_action(
            "Pass either since or cursor to project.ops, then request the page again.",
        ));
    }
    let limit = bounded_limit(args.limit)?;
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let cursor = match args.since.as_deref() {
        None => args.cursor,
        Some(reference) => Some(cut_core::diff::resolve_ref(
            &store.project,
            &reference.to_string(),
        )?),
    };
    let page = store
        .log
        .page_after(cursor.as_deref(), limit, MAX_SYNC_BYTES)?;
    Ok(VerbResult::ok(json!({
        "ops": page.ops,
        "cursor": cursor,
        "next_cursor": page.next_cursor,
        "has_more": page.has_more,
        "limit": limit,
        "encoded_bytes": page.encoded_bytes,
        "undo_available": store.undo_available(),
        "redo_available": store.redo_available(),
        "project_revision": store.log.current_revision()?,
    })))
}

pub(super) async fn project_state(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    let result = project_state_inner(state, args).await?;
    Ok(if crate::projects_index::is_ui_window_actor(&actor) {
        crate::projects_index::with_rebuilt_notice_for(result, &actor)
    } else {
        result
    })
}

async fn project_state_inner(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    let args: StateArgs = parse_args(args)?;
    let limit = bounded_limit(args.limit)?;
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let Some(since_revision) = args.since_revision else {
        return snapshot(state, store, "cold");
    };
    let page = match store
        .log
        .page_after(Some(&since_revision), limit, MAX_SYNC_BYTES)
    {
        Ok(page) => page,
        Err(error) if error.code == error_codes::NOT_FOUND => {
            return snapshot(state, store, "invalid_revision")
        }
        // A single valid operation can exceed the delta byte cap. It is not a
        // malformed request: return the canonical full-state fallback rather
        // than leaving a reconnect unable to converge.
        Err(error) if error.code == error_codes::INVALID_ARGS => {
            return snapshot(state, store, "delta_too_large")
        }
        Err(error) => return Err(error),
    };
    if page.has_more {
        return snapshot(state, store, "too_old");
    }
    let Some((changes, affected)) = bounded_changes(&page.ops) else {
        return snapshot(state, store, "unsupported_delta");
    };
    // This is ephemeral B5-to-B6 evidence, but it remains revision-bound just
    // like the rest of a delta. Always include it so a supported later mutation
    // can explicitly clear the receipt rather than leave the client carrying a
    // prior revision's authority until its next full snapshot.
    let portable_b5_receipt = store.current_relink_receipt()?;
    let project_identity = super::path_free_project_identity(store)?;
    let mut result = json!({
        "sync": {
            "mode": "delta",
            "from_revision": since_revision,
            "project_revision": store.log.current_revision()?,
            "project_identity": project_identity,
            "ops": page.ops,
            "changes": changes,
            "affected": affected,
            "encoded_bytes": page.encoded_bytes,
            "portable_b5_receipt": portable_b5_receipt,
        }
    });
    with_proxy_check(state, store, &mut result);
    Ok(VerbResult::ok(result))
}

fn snapshot(state: &AppState, store: &ProjectStore, reason: &str) -> Result<VerbResult, CutError> {
    let mut result = super::full_project_state(
        store,
        json!({
            "mode": "snapshot",
            "reason": reason,
            "project_revision": store.log.current_revision()?,
        }),
    )?;
    with_proxy_check(state, store, &mut result);
    Ok(VerbResult::ok(result))
}

/// While the opened project's proxies are being checked (they are held back
/// and not used yet), say so: `proxy_check {state:"checking", job_id, assets}`.
/// Absent otherwise. The check job's end is the moment to read the project again.
fn with_proxy_check(state: &AppState, store: &ProjectStore, result: &mut Value) {
    if let (Some(check), Some(object)) = (
        crate::dispatch::media::proxy_check_status(state, &store.dir),
        result.as_object_mut(),
    ) {
        object.insert("proxy_check".into(), check);
    }
}

/// Return only state changes the UI can apply without replaying Cut's full
/// editor reducer. Any verb outside this narrow, lossless set returns `None`,
/// forcing the truthful full-state fallback instead of guessing at timeline
/// mutations such as ripple edits.
fn bounded_changes(ops: &[OpRecord]) -> Option<(Vec<Value>, Value)> {
    let mut changes = Vec::with_capacity(ops.len());
    let mut markers = 0usize;
    let mut assets = 0usize;
    let mut project = 0usize;
    for op in ops {
        let change = match op.verb.as_str() {
            "edit.add_marker" => {
                let marker = op
                    .effects
                    .iter()
                    .find_map(|effect| effect.detail.get("added_marker"))?
                    .clone();
                markers += 1;
                json!({"kind":"marker_upsert", "marker": marker})
            }
            "edit.remove_marker" => {
                let id = op.args.get("id")?.as_str()?;
                markers += 1;
                json!({"kind":"marker_remove", "id": id})
            }
            "media.import" => {
                let detail = op.effects.iter().find_map(|effect| {
                    effect
                        .detail
                        .get("asset_id")
                        .zip(effect.detail.get("asset"))
                })?;
                assets += 1;
                json!({"kind":"asset_upsert", "id": detail.0, "asset": detail.1})
            }
            "media.remove" => {
                let id = op
                    .effects
                    .iter()
                    .find_map(|effect| effect.detail.get("asset_id"))?
                    .as_str()?;
                assets += 1;
                json!({"kind":"asset_remove", "id": id})
            }
            "project.rename" => {
                let name = op.args.get("name")?.as_str()?;
                project += 1;
                json!({"kind":"project_name", "name": name})
            }
            _ => return None,
        };
        changes.push(change);
    }
    Some((
        changes,
        json!({"markers": markers, "assets": assets, "project": project}),
    ))
}

#[cfg(test)]
mod tests;
