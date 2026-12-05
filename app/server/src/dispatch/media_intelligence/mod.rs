//! Cited, rebuildable media-evidence index and read-only search contracts.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

mod build;
mod inspect;
mod markers;
mod merge;
mod model;
mod navigation;
mod search;
mod status;
mod visual;

use build::{build_index, publish_index};
use inspect::{inspect_media_value, inspect_range_value, InspectMediaArgs, InspectRangeArgs};
use merge::merge_index;
use model::{current_bindings, load_index, ProjectSnapshot, ALL_KINDS};
use search::{search_value, SearchArgs};
use status::status_value;

#[cfg(test)]
mod planted_report_tests;
#[cfg(test)]
mod tests;

#[derive(Debug, serde::Deserialize)]
struct ScopeArgs {
    asset_ids: Option<Vec<String>>,
}

#[derive(Debug, serde::Deserialize)]
struct RebuildArgs {
    asset_ids: Option<Vec<String>>,
    kinds: Option<Vec<String>>,
}

async fn project_snapshot(state: &AppState) -> Result<ProjectSnapshot, CutError> {
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    Ok(ProjectSnapshot {
        dir: store.dir.clone(),
        revision: store.log.current_revision()?,
        project: store.project.clone(),
    })
}

fn validated_kinds(kinds: Option<Vec<String>>) -> Result<BTreeSet<String>, CutError> {
    let kinds: BTreeSet<String> = kinds
        .unwrap_or_else(|| ALL_KINDS.iter().map(|kind| kind.to_string()).collect())
        .into_iter()
        .collect();
    if kinds.is_empty() || kinds.iter().any(|kind| !ALL_KINDS.contains(&kind.as_str())) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "unknown or empty media intelligence kind set",
            "kinds is empty or contains an unknown evidence kind",
        ).with_suggested_action("Pass transcript, visual, scene, beat, marker, or metadata in kinds to media.intelligence_rebuild."));
    }
    Ok(kinds)
}

pub(super) async fn media_intelligence_status(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    let args: ScopeArgs = parse_args(args)?;
    let snapshot = project_snapshot(state).await?;
    Ok(VerbResult::ok(status_value(
        &snapshot,
        args.asset_ids.as_deref(),
    )?))
}

pub(super) async fn media_intelligence_rebuild(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    let args: RebuildArgs = parse_args(args)?;
    let kinds = validated_kinds(args.kinds)?;
    let snapshot = project_snapshot(state).await?;
    let selected = args
        .asset_ids
        .map(|ids| ids.into_iter().collect::<BTreeSet<_>>());
    let selected_vec = selected
        .as_ref()
        .map(|ids| ids.iter().cloned().collect::<Vec<_>>());
    let all_bindings = current_bindings(&snapshot, None)?;
    let bindings = current_bindings(&snapshot, selected_vec.as_deref())?;
    let existing = load_index(&snapshot.dir);
    let job = state.jobs.create("media_intelligence");
    let job_id = job.job_id.clone();
    let jobs = state.jobs.clone();
    let state = state.clone();
    jobs.spawn_limited(&job_id, "analysis", ANALYSIS_MAX_RUNNING, async move {
        state.jobs.progress(
            &job.job_id,
            0.1,
            Some("deriving cited media evidence (background)".into()),
        );
        let result = run_blocking_cancellable("media intelligence rebuild", {
            let snapshot = snapshot.clone();
            let kinds = kinds.clone();
            let selected = selected.clone();
            move |cancellation| {
                let rebuilt = build_index(&snapshot, bindings, kinds.clone(), cancellation)?;
                merge_index(
                    &snapshot,
                    all_bindings,
                    existing,
                    rebuilt,
                    selected.as_ref(),
                    &kinds,
                )
            }
        })
        .await;
        if let Some(reason) = crate::jobs::current_job_cancellation().reason() {
            return state.jobs.cancel_from_worker(&job.job_id, reason);
        }
        let index = match result {
            Ok(index) => index,
            Err(error) => return state.jobs.fail(&job.job_id, error),
        };
        state.jobs.progress(
            &job.job_id,
            0.85,
            Some("validating project identity before publication".into()),
        );
        let current = match project_snapshot(&state).await {
            Ok(current) => current,
            Err(error) => return state.jobs.fail(&job.job_id, error),
        };
        if current.dir != snapshot.dir || current.revision != snapshot.revision {
            return state.jobs.fail(
                &job.job_id,
                CutError::new(
                    error_codes::CONFLICT,
                    "The project changed while search results were being prepared",
                    "the open project changed before its new search results could be saved",
                )
                .with_suggested_action("Rebuild media search results for the currently open project."),
            );
        }
        if let Err(error) = publish_index(&snapshot, &index) {
            return state.jobs.fail(&job.job_id, error);
        }
        let mut coverage = BTreeMap::<String, usize>::new();
        for entry in &index.entries {
            *coverage.entry(entry.kind.clone()).or_default() += 1;
        }
        // A bound receipt that could not be read leaves its kind out of the
        // asset's coverage (build.rs); say so instead of a plain "done".
        let mut warnings: Vec<String> = Vec::new();
        for binding in &index.bindings {
            let covered = index.coverage.get(&binding.asset_id);
            let has = |kind: &str| covered.is_some_and(|kinds| kinds.iter().any(|k| k == kind));
            for (kind, bound) in [
                ("transcript", binding.transcript_sha256.is_some()),
                ("scene", binding.perception_sha256.is_some()),
                ("beat", binding.perception_sha256.is_some()),
            ] {
                if bound && index.selected_kinds.iter().any(|k| k == kind) && !has(kind) {
                    warnings.push(format!(
                        "{}: the {kind} evidence could not be read, so it is not searchable; run the analysis for this asset again",
                        binding.asset_id
                    ));
                }
            }
        }
        let result = json!({
            "schema": index.schema,
            "index_id": index.index_id,
            "entry_count": index.entries.len(),
            "assets": index.bindings.len(),
            "coverage": coverage,
            "warnings": warnings,
        });
        if warnings.is_empty() {
            state.jobs.finish(&job.job_id, result);
        } else {
            state.jobs.finish_with_warnings(&job.job_id, result);
        }
    });
    Ok(VerbResult::ok(json!({"job_id": job_id})))
}

pub(super) async fn media_intelligence_search(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    let args: SearchArgs = parse_args(args)?;
    let snapshot = project_snapshot(state).await?;
    let mut result = search_value(snapshot.clone(), args).await?;
    if let Some(hits) = result["hits"].as_array_mut() {
        for hit in hits {
            let Some(asset_id) = hit["asset_id"].as_str() else {
                continue;
            };
            let Some(asset) = snapshot.project.assets.get(asset_id) else {
                continue;
            };
            let status = crate::dispatch::inspect_asset_record_cached(
                state,
                &snapshot.dir,
                asset_id,
                &asset.path,
                &asset.hash,
            )
            .await?;
            let changed = status.kind == crate::dispatch::VerdictKind::Changed;
            hit["changed"] = json!(changed);
            if changed {
                hit["available"] = json!(false);
                hit["cause"] =
                    json!("This source changed on disk since it was added to this project.");
                hit["suggested_action"] = json!(
                    "Open Assets to relink or use the new file before previewing this result."
                );
            }
        }
    }
    Ok(VerbResult::ok(result))
}

pub(super) async fn inspect_media(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    let args: InspectMediaArgs = parse_args(args)?;
    Ok(VerbResult::ok(inspect_media_value(
        &project_snapshot(state).await?,
        args.asset_ids,
    )?))
}

pub(super) async fn inspect_range(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    let args: InspectRangeArgs = parse_args(args)?;
    Ok(VerbResult::ok(inspect_range_value(
        &project_snapshot(state).await?,
        args.index_id.as_deref(),
        &args.evidence_ids,
    )?))
}

pub(super) async fn validate_evidence_attachments(
    state: &AppState,
    index_id: Option<&str>,
    evidence_ids: &[String],
) -> Result<Option<String>, CutError> {
    match (evidence_ids.is_empty(), index_id) {
        (true, None) => Ok(None),
        (false, Some(index_id)) => inspect_range_value(
            &project_snapshot(state).await?,
            Some(index_id),
            evidence_ids,
        )
        .map(|_| Some(index_id.to_string()))
        .map_err(|error| {
            CutError::new(
                &error.code,
                "invalid cited-moment attachments",
                error.cause,
            )
            .with_suggested_action(error.suggested_action.unwrap_or_else(||
                "Search for current cited moments, then attach their ids and matching search result id.".into()
            ))
        }),
        _ => Err(CutError::new(
            error_codes::INVALID_ARGS,
            "incomplete cited-moment attachments",
            "one cited-moment field was supplied without the other",
        ).with_suggested_action("Pass both evidence_ids and the matching evidence_index_id from media.intelligence_search, or omit both.")),
    }
}
