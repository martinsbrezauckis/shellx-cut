//! Bounded, path-free project Health & Recovery read surface.
//!
//! This is deliberately separate from `project.state`: checking derived media
//! files is filesystem work, so a normal state sync must never pay for it. The
//! journal is validated before every page; a failed identity check returns an
//! honest journal-only report and refuses to describe stale membership.

use super::*;

mod cache_storage;
mod media_page;
use cache_storage::editing_cache_report;
use media_page::{checked_media_page, unavailable_media_page};

pub(super) const DEFAULT_HEALTH_LIMIT: usize = 64;
pub(super) const MAX_HEALTH_LIMIT: usize = 128;

#[derive(serde::Deserialize, Default)]
struct HealthArgs {
    cursor: Option<String>,
    revision: Option<String>,
    limit: Option<usize>,
}

pub(super) async fn project_health(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    let args: HealthArgs = parse_args(args)?;
    let limit = health_limit(args.limit)?;
    if args.cursor.is_some() && args.revision.is_none() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "project.health cursor requires a project revision",
            "the cursor alone cannot identify the project version for this page",
        )
        .with_suggested_action(
            "Pass the project_revision from the first project.health page alongside this cursor.",
        ));
    }

    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let (revision, record_count) = match store.log.current_revision_and_count() {
        Ok(summary) => summary,
        Err(error) => return Ok(VerbResult::ok(unavailable_report(store, limit, &error))),
    };
    if let Some(expected) = args.revision.as_deref() {
        if revision.as_deref() != Some(expected) {
            return Err(CutError::new(
                error_codes::CONFLICT,
                "project changed while Health & Recovery was paging assets",
                "the supplied revision no longer matches the validated journal head",
            )
            .with_suggested_action("restart project.health without cursor or revision"));
        }
    }

    let mut media = checked_media_page(store, args.cursor.as_deref(), limit)?;
    let records: Vec<_> = media["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = row["asset"].as_str()?;
            let asset = store.project.assets.get(id)?;
            Some((id.to_owned(), asset.path.clone(), asset.hash.clone()))
        })
        .collect();
    let project_dir = store.dir.clone();
    let editing_cache = args.cursor.is_none().then(|| editing_cache_report(store));
    let journal = journal_report(store, "verified", Some(record_count), None);
    drop(guard);
    let mut offline = 0usize;
    let mut changed_count = 0usize;
    for (row, (id, path, hash)) in media["assets"]
        .as_array_mut()
        .expect("checked page has assets")
        .iter_mut()
        .zip(records)
    {
        let status =
            crate::dispatch::inspect_asset_record_cached(state, &project_dir, &id, &path, &hash)
                .await?;
        match status.kind {
            crate::dispatch::VerdictKind::Changed => {
                row["source"] = json!("changed");
                changed_count += 1;
            }
            crate::dispatch::VerdictKind::Missing
            | crate::dispatch::VerdictKind::UnverifiedRecord => {
                row["source"] = json!("offline");
                offline += 1;
            }
            crate::dispatch::VerdictKind::Unchanged | crate::dispatch::VerdictKind::NotChecked => {
                row["source"] = json!("available")
            }
        }
        if row["source"] == "changed" {
            row["cause"] = json!("This source changed on disk since it was added to this project.");
            row["suggested_action"] = json!("Open Assets to relink or use the new file.");
        } else if status.kind == crate::dispatch::VerdictKind::UnverifiedRecord {
            row["cause"] = json!("This source cannot be checked as safe project media.");
            row["suggested_action"] = json!("Open Assets to relink or add the source again.");
        }
    }
    media["page"]["offline"] = json!(offline);
    media["page"]["changed_count"] = json!(changed_count);
    let mut result = Map::new();
    result.insert("schema".into(), json!("shellx-cut/project-health/1"));
    if let Some(revision) = revision {
        result.insert("project_revision".into(), json!(revision));
    }
    result.insert("journal".into(), journal);
    if let Some(editing_cache) = editing_cache {
        result.insert("editing_cache".into(), editing_cache);
    }
    result.insert("media".into(), media);
    Ok(VerbResult::ok(Value::Object(result)))
}

fn health_limit(limit: Option<usize>) -> Result<usize, CutError> {
    let limit = limit.unwrap_or(DEFAULT_HEALTH_LIMIT);
    if (1..=MAX_HEALTH_LIMIT).contains(&limit) {
        Ok(limit)
    } else {
        Err(CutError::new(
            error_codes::INVALID_ARGS,
            "Health & Recovery page limit is outside the supported range",
            format!("the requested limit is {limit}"),
        )
        .with_suggested_action(format!(
            "Pass a limit from 1 through {MAX_HEALTH_LIMIT} to project.health."
        )))
    }
}

fn unavailable_report(store: &ProjectStore, limit: usize, error: &CutError) -> Value {
    let status = if error.code == error_codes::CONFLICT {
        "attention"
    } else {
        "unavailable"
    };
    json!({
        "schema": "shellx-cut/project-health/1",
        "journal": journal_report(store, status, None, Some(error)),
        "media": unavailable_media_page(limit),
    })
}

fn journal_report(
    store: &ProjectStore,
    live_status: &str,
    record_count: Option<usize>,
    identity_error: Option<&CutError>,
) -> Value {
    let open = store.open_health();
    let recovered = open.journal_tail_recovery.is_some()
        || open.cache == cut_core::ProjectCacheHealth::Rebuilt
        || open.snapshot == cut_core::ProjectSnapshotHealth::Rejected
        || !open.format_fits.is_empty();
    let status = if identity_error.is_some() {
        live_status
    } else if recovered {
        "recovered"
    } else {
        live_status
    };
    let mut notices = Vec::new();
    if let Some(recovery) = &open.journal_tail_recovery {
        notices.push(json!({
            "code": "journal_tail_recovered",
            "message": "A malformed final journal record was quarantined while this project opened.",
            "discarded_bytes": recovery.discarded_end.saturating_sub(recovery.discarded_start),
            "discarded_start": recovery.discarded_start,
            "discarded_end": recovery.discarded_end,
        }));
    }
    if open.cache == cut_core::ProjectCacheHealth::Rebuilt {
        notices.push(json!({
            "code": "project_cache_rebuilt",
            "message": "The disposable project cache did not match journal replay and was rebuilt from the journal.",
        }));
    }
    if open.snapshot == cut_core::ProjectSnapshotHealth::Rejected {
        notices.push(json!({
            "code": "history_snapshot_rejected",
            "message": "A disposable history snapshot failed verification and was ignored.",
        }));
    }
    for fit in &open.format_fits {
        notices.push(json!({
            "code": "project_format_reduced",
            "message": fit.message(),
            "sequence": fit.sequence,
            "from": {"width": fit.from.0, "height": fit.from.1, "fps": fit.from.2},
            "to": {"width": fit.to.0, "height": fit.to.1, "fps": fit.to.2},
        }));
    }
    if identity_error.is_some() {
        notices.push(json!({
            "code": "identity_revalidation_failed",
            "message": "The journal cannot be safely revalidated now; close and reopen the project before relying on project health.",
        }));
    }
    let mut journal = Map::new();
    journal.insert("status".into(), json!(status));
    journal.insert("cache".into(), json!(open.cache.as_str()));
    let mut snapshot = Map::new();
    snapshot.insert("status".into(), json!(open.snapshot.as_str()));
    if let Some(prefix_ops) = open.snapshot.prefix_ops() {
        snapshot.insert("prefix_ops".into(), json!(prefix_ops));
    }
    journal.insert("snapshot".into(), Value::Object(snapshot));
    if let Some(record_count) = record_count {
        journal.insert("log_records".into(), json!(record_count));
    }
    journal.insert("notices".into(), Value::Array(notices));
    Value::Object(journal)
}

#[cfg(test)]
mod tests;

/// Item 141: one warning per format reduced while the project opened, for
/// the `project.open` result (the agent) and the app's open message.
pub(super) fn format_reduced_warnings(
    open: &cut_core::ProjectOpenHealth,
) -> Vec<cut_core::VerbWarning> {
    open.format_fits
        .iter()
        .map(|fit| {
            let mut detail = serde_json::Map::new();
            detail.insert(
                "from".into(),
                json!({"width": fit.from.0, "height": fit.from.1, "fps": fit.from.2}),
            );
            detail.insert(
                "to".into(),
                json!({"width": fit.to.0, "height": fit.to.1, "fps": fit.to.2}),
            );
            detail.insert("sequence".into(), json!(fit.sequence));
            detail.insert(
                "suggested_action".into(),
                json!("keep it, or set another format with project.format {width, height, fps}"),
            );
            cut_core::VerbWarning {
                code: "project_format_reduced".into(),
                message: fit.message(),
                detail,
            }
        })
        .collect()
}
