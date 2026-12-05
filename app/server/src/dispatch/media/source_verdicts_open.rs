//! Project-open source verdict pass.
//!
//! Warm open: reads the single local index file and checks `(len, mtime_nanos)`
//! for every asset (`0` full hash reads).
//! Cold open: returns from `project.open` without waiting and runs one
//! background worker that checks timeline-referenced assets before unused ones,
//! skipping any `(canonical_path, recorded_hash)` already checked on demand.

use super::source_verdicts::SourceVerdicts;
use super::verified_asset;
use crate::state::AppState;
use cut_core::ProjectStore;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(crate) struct OpenVerdictCandidate {
    pub(crate) asset_id: String,
    pub(crate) recorded_path: String,
    pub(crate) recorded_hash: String,
}

/// Partition the project's assets so timeline-referenced sources are checked
/// before unused tray sources.
pub(crate) fn collect_open_verdict_candidates(store: &ProjectStore) -> Vec<OpenVerdictCandidate> {
    let referenced: HashSet<&str> = cut_core::asset_references::all(&store.project)
        .into_iter()
        .map(|reference| reference.asset)
        .collect();
    let mut timeline = Vec::new();
    let mut unused = Vec::new();
    for (id, asset) in &store.project.assets {
        let on_timeline = referenced.contains(id.as_str());
        let item = OpenVerdictCandidate {
            asset_id: id.clone(),
            recorded_path: asset.path.clone(),
            recorded_hash: asset.hash.clone(),
        };
        if on_timeline {
            timeline.push(item);
        } else {
            unused.push(item);
        }
    }
    timeline.sort_by(|a, b| a.asset_id.cmp(&b.asset_id));
    unused.sort_by(|a, b| a.asset_id.cmp(&b.asset_id));
    timeline.extend(unused);
    timeline
}

/// Flush any prior project's pending verdicts, load the opening project's single
/// local verdict index off the async runtime thread, and snapshot timeline-first
/// source candidates.
pub(crate) async fn prepare_open_source_verdicts(
    state: &AppState,
    store: &ProjectStore,
) -> (Vec<OpenVerdictCandidate>, u64) {
    let candidates = collect_open_verdict_candidates(store);
    let generation = state.source_verdicts.switch_project_async(&store.dir).await;
    (candidates, generation)
}

/// Start source verification first, so the proxy-check terminal refresh can
/// wait for this exact open pass even when the pass finishes quickly.
pub(crate) fn start_open_media_checks(
    state: &AppState,
    held: super::proxy_trust::HeldProxies,
    dir: &Path,
    prepared: (Vec<OpenVerdictCandidate>, u64),
) {
    start_open_source_verdicts(state, dir, prepared.0, prepared.1);
    super::check_held_proxies(state, held, prepared.1);
}

struct FinishPassGuard {
    verdicts: Arc<SourceVerdicts>,
    dir: PathBuf,
    generation: u64,
}

impl Drop for FinishPassGuard {
    fn drop(&mut self) {
        self.verdicts
            .mark_open_pass_finished(&self.dir, self.generation);
    }
}

/// Run the Tier-1 fast-stat check and, for any uncached/drifted files, spawn
/// one background worker without making `project.open` wait.
pub(crate) fn start_open_source_verdicts(
    state: &AppState,
    dir: &Path,
    candidates: Vec<OpenVerdictCandidate>,
    generation: u64,
) {
    if candidates.is_empty() {
        return;
    }
    let Some(cancel) = state
        .source_verdicts
        .mark_open_pass_started(dir, generation)
    else {
        return;
    };
    let verdicts = state.source_verdicts.clone();
    let dir = dir.to_path_buf();
    tokio::spawn(async move {
        let _finish = FinishPassGuard {
            verdicts: verdicts.clone(),
            dir: dir.clone(),
            generation,
        };
        let verdicts_blocking = verdicts.clone();
        let dir_blocking = dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            run_open_pass_sync(&verdicts_blocking, &dir_blocking, candidates, &cancel);
        })
        .await;
    });
}

fn run_open_pass_sync(
    verdicts: &SourceVerdicts,
    dir: &Path,
    candidates: Vec<OpenVerdictCandidate>,
    cancel: &AtomicBool,
) {
    let mut misses = Vec::new();
    for candidate in candidates {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        if verified_asset::tier1_check_only(
            verdicts,
            dir,
            Some(&candidate.asset_id),
            &candidate.recorded_path,
            &candidate.recorded_hash,
        )
        .is_none()
        {
            misses.push(candidate);
        }
    }

    for candidate in misses {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        #[cfg(test)]
        verdicts.notify_open_pass_before_tier2(&candidate.asset_id);
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let _ = verified_asset::verify_source_sync(
            verdicts,
            dir,
            Some(&candidate.asset_id),
            &candidate.recorded_path,
            &candidate.recorded_hash,
            true,
        );
    }
    verdicts.flush_local_index(dir);
}
