//! Bounded readable-picture reports for media.check.

use super::*;

/// media.check{asset?} — live source status for Assets and agent checks.
/// A changed verdict is reported separately from missing/unreadable files.
/// A cold, pending verdict is never shown as a warning. Existing images are
/// decoded only after source identity is checked; each call has a bounded
/// picture pass and source verification runs off the runtime thread.
pub(crate) async fn media_check(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    media_check_with(state, args, decode_picture_with_deadline).await
}

pub(super) async fn decode_picture_with_deadline(
    source: PathBuf,
    deadline: std::time::Instant,
    pass: crate::picture_checks::PassToken,
) -> Result<Option<bool>, CutError> {
    run_blocking("media.check.picture", move || {
        let _pass = pass;
        let budget = deadline.saturating_duration_since(std::time::Instant::now());
        match cut_media::picture_decode::check_with_budget(&source, budget) {
            Ok(()) => Ok(Some(true)),
            Err(error) if error.code == error_codes::UNREADABLE_MEDIA => Ok(Some(false)),
            Err(error)
                if error.message == "operation timed out"
                    && budget < std::time::Duration::from_secs(10) =>
            {
                Ok(None)
            }
            Err(error) if error.message == "operation timed out" => Ok(Some(false)),
            Err(error) => Err(error),
        }
    })
    .await
}

pub(super) async fn media_check_with<F, Fut>(
    state: &AppState,
    args: Value,
    decode: F,
) -> Result<VerbResult, CutError>
where
    F: Fn(PathBuf, std::time::Instant, crate::picture_checks::PassToken) -> Fut,
    Fut: std::future::Future<Output = Result<Option<bool>, CutError>>,
{
    #[derive(serde::Deserialize)]
    struct Args {
        asset: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let project_dir = store.dir.clone();
    // Snapshot only the report's facts, not transcripts or whole tracks. The
    // bounded decoder must never hold the project lock while it runs.
    let sources = store
        .project
        .assets
        .iter()
        .filter(|(id, _)| a.asset.as_ref().is_none_or(|want| want == *id))
        .map(|(id, asset)| {
            let referenced = cut_core::asset_references::references(&store.project, id)
                .iter()
                .map(|reference| {
                    (
                        reference.track as *const cut_core::Track,
                        reference.clip as *const cut_core::MediaClip,
                    )
                })
                .collect::<std::collections::HashSet<_>>()
                .len();
            (
                id.clone(),
                asset.path.clone(),
                asset.hash.clone(),
                asset_source_path(&store.dir, asset),
                asset
                    .probe
                    .as_ref()
                    .and_then(|probe| probe["kind"].as_str())
                    == Some("image"),
                referenced,
            )
        })
        .collect::<Vec<_>>();
    drop(guard);
    let mut rows = Vec::new();
    let mut offline = 0usize;
    let mut changed_count = 0usize;
    // A concurrent caller reports cached verdicts and pending pictures. It
    // never queues another decoder pass behind the current one.
    let pass = state.picture_checks.try_begin();
    let deadline = std::time::Instant::now() + crate::picture_checks::PASS_BUDGET;
    let mut decoded = 0usize;
    for (id, path, hash, p, image, referenced) in sources {
        let mut status =
            inspect_asset_record_cached(state, &project_dir, &id, &path, &hash).await?;
        let mut verified_now = false;
        // Project-open verification owns cold misses. After it settles, a
        // changed stat is verified on a blocking worker, so one media.check
        // reveals every changed source rather than waiting for later polls.
        if status.kind == VerdictKind::NotChecked && !state.source_verdicts.open_pass_running() {
            let checked = verified_asset_record(state, &project_dir, &path, &hash).await;
            verified_now = checked.is_ok();
            status = inspect_asset_record_cached(state, &project_dir, &id, &path, &hash).await?;
            if status.kind == VerdictKind::NotChecked {
                if let Err(error) = checked {
                    if error.message == "This media file changed since it was added to this project"
                    {
                        status.kind = VerdictKind::Changed;
                        status.cause = Some(error.cause);
                        status.suggested_action = error.suggested_action;
                    } else if error.message == "Cut's private data cannot be used as project media"
                    {
                        status.kind = VerdictKind::UnverifiedRecord;
                        status.cause = Some(error.cause);
                        status.suggested_action = error.suggested_action;
                    }
                }
            }
        }
        let changed = status.kind == VerdictKind::Changed;
        let unverified = status.kind == VerdictKind::UnverifiedRecord;
        changed_count += usize::from(changed);
        let key = crate::picture_checks::SourceKey::capture(&p);
        let exists = key.is_some();
        let modified_ms = if exists && !unverified {
            source_modified_ms(&p)
        } else {
            None
        };
        let readable = if !exists {
            Some(false)
        } else if unverified
            || changed
            || (image && status.kind == VerdictKind::NotChecked && !verified_now)
        {
            None
        } else if !image {
            Some(true)
        } else {
            let key = key.expect("existing file has an identity");
            if let Some(verdict) = state.picture_checks.get(&key) {
                Some(verdict)
            } else if let Some(pass) = pass.as_ref().filter(|_| {
                decoded < crate::picture_checks::MAX_PICTURES_PER_PASS
                    && std::time::Instant::now() < deadline
            }) {
                decoded += 1;
                let outcome = tokio::time::timeout_at(
                    tokio::time::Instant::from_std(deadline),
                    decode(p.clone(), deadline, pass.clone()),
                )
                .await;
                let (verdict, cacheable) = match outcome {
                    Ok(Ok(verdict)) => (verdict, verdict.is_some()),
                    Ok(Err(_)) => (None, false),
                    Err(_) => (None, false),
                };
                // File replacement during decode cannot give the replacement
                // the old source's verdict.
                if crate::picture_checks::SourceKey::capture(&p).as_ref() == Some(&key) {
                    if let Some(verdict) = verdict.filter(|_| cacheable) {
                        state.picture_checks.insert(key, verdict);
                    }
                    verdict
                } else {
                    None
                }
            } else {
                None
            }
        };
        if readable == Some(false) || unverified {
            offline += 1;
        }
        let mut row = json!({
            "asset": id,
            "path": path,
            "exists": exists,
            "changed": changed,
            "unverified": unverified,
            "referenced": referenced,
        });
        if let Some(modified_ms) = modified_ms {
            row["modified_ms"] = json!(modified_ms);
        }
        if let Some(readable) = readable {
            row["readable"] = json!(readable);
        }
        if changed || unverified {
            if let Some(cause) = status.cause {
                row["cause"] = json!(cause);
            }
            if let Some(action) = status.suggested_action {
                row["suggested_action"] = json!(action);
            }
        }
        rows.push(row);
    }
    if a.asset.is_some() && rows.is_empty() {
        return Err(CutError::new(
            error_codes::NOT_FOUND,
            "no such asset".to_string(),
            "the requested asset id is absent from this project",
        )
        .with_suggested_action(
            "call project.state and use an id from project.assets, then retry",
        ));
    }
    Ok(VerbResult::ok(json!({
        "count": rows.len(),
        "offline": offline,
        "offline_count": offline,
        "changed_count": changed_count,
        "assets": rows,
    })))
}
