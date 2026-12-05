//! Global Library source, relink, and bounded-query handlers.

use super::*;

/// NOT_FOUND error for an unknown library item id.
pub(super) fn no_lib_item(id: &str) -> CutError {
    CutError::new(
        error_codes::NOT_FOUND,
        format!("no library item '{id}'"),
        format!("item '{id}' is absent from the current library"),
    )
    .with_suggested_action("Call library.list and choose an item id from its results.")
}

#[path = "library_source_identity.rs"]
mod source_identity;
use source_identity::same_source;

/// Resolve library.add's source: a `path` (a file to add) OR an `asset` id in the
/// OPEN project (→ its source path + already-computed content hash).
async fn resolve_library_source(
    state: &AppState,
    path: Option<String>,
    asset: Option<String>,
) -> Result<(PathBuf, Vec<crate::project_copy_source::Admission>), CutError> {
    match (path, asset) {
        (Some(_), Some(_)) => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "library.add needs exactly one of path or asset",
                "both path and asset were supplied for one library item",
            )
            .with_suggested_action("Pass only path or only asset to library.add."));
        }
        (Some(p), None) => {
            let path = PathBuf::from(p);
            let canonical = match path.canonicalize() {
                Ok(canonical) => canonical,
                // A path that does not exist is no project asset's source and cannot be copied:
                // the add itself refuses it with its own "does not exist" answer, as before.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Ok((path, Vec::new()));
                }
                Err(_) => {
                    return Err(CutError::new(
                        error_codes::CONFLICT,
                        "Cannot identify this Library source",
                        "Cut could not identify the selected file.",
                    )
                    .with_suggested_action(
                        "Choose an existing, accessible media file and try again.",
                    ));
                }
            };
            let records = {
                let guard = state.project.read().await;
                if let Some(store) = guard.as_ref() {
                    let mut records = Vec::new();
                    for (asset_id, asset) in &store.project.assets {
                        let recorded = Path::new(&asset.path);
                        let resolved = if recorded.is_absolute() {
                            recorded.to_path_buf()
                        } else {
                            store.dir.join(recorded)
                        };
                        if same_source(&resolved, &canonical, asset_id)? {
                            records.push((
                                asset_id.clone(),
                                asset.path.clone(),
                                asset.hash.clone(),
                                asset.full_file_digest.clone(),
                                state.jobs.media_digest_pending(asset_id),
                            ));
                        }
                    }
                    Some((store.dir.clone(), records))
                } else {
                    None
                }
            };
            let mut admissions = Vec::new();
            if let Some((project_dir, records)) = records {
                let choices = crate::project_copy_source::ProjectSourceChoices::load(&project_dir);
                for (asset_id, recorded_path, recorded_hash, full_file_digest, checking_now) in
                    records
                {
                    let admission = crate::project_copy_source::admit_for_library(
                        &choices,
                        &project_dir,
                        &recorded_path,
                        &recorded_hash,
                        full_file_digest.as_deref(),
                        checking_now,
                    )?;
                    if !same_source(&admission.canonical, &canonical, &asset_id)? {
                        let name = Path::new(&recorded_path)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        return Err(CutError::new(
                            error_codes::CONFLICT,
                            format!("{name} changed location while being checked."),
                            format!("{name} resolved to a different file during the Library check"),
                        ).with_suggested_action("Relink this file or add it to the project again, then add it to the Library."));
                    }
                    admissions.push(admission);
                }
            }
            return Ok((
                if admissions.is_empty() {
                    path
                } else {
                    canonical
                },
                admissions,
            ));
        }
        (None, Some(aid)) => {
            let (project_dir, recorded_path, recorded_hash, full_file_digest) = {
                let guard = state.project.read().await;
                let store = guard.as_ref().ok_or_else(no_project)?;
                let a = store.project.assets.get(&aid).ok_or_else(|| {
                    CutError::new(
                        error_codes::NOT_FOUND,
                        format!("no asset '{aid}' in the open project"),
                        "the open project has no asset with that id",
                    )
                    .with_suggested_action(
                        "Call project.state for current asset ids, or pass a file path to library.add.",
                    )
                })?;
                (
                    store.dir.clone(),
                    a.path.clone(),
                    a.hash.clone(),
                    a.full_file_digest.clone(),
                )
            };
            let choices = crate::project_copy_source::ProjectSourceChoices::load(&project_dir);
            let admission = crate::project_copy_source::admit_for_library(
                &choices,
                &project_dir,
                &recorded_path,
                &recorded_hash,
                full_file_digest.as_deref(),
                state.jobs.media_digest_pending(&aid),
            )?;
            return Ok((admission.canonical.clone(), vec![admission]));
        }
        (None, None) => {}
    }
    Err(CutError::new(
        error_codes::INVALID_ARGS,
        "library.add needs path or asset".to_string(),
        "neither path nor asset was supplied",
    )
    .with_suggested_action("Pass a file path or an in-project asset id to library.add."))
}

/// library.add{path?|asset?, name?, tags?, folder?, copy?, source?} — validate +
/// classify (ffprobe) + content-hash, then LINK (default) or COPY into the library.
pub(in crate::dispatch) async fn library_add(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        path: Option<String>,
        asset: Option<String>,
        name: Option<String>,
        tags: Option<Vec<String>>,
        folder: Option<String>,
        copy: Option<bool>,
        source: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let (name, tags, folder) = (a.name, a.tags.unwrap_or_default(), a.folder);
    let copy = a.copy.unwrap_or(false);
    let source = a.source.unwrap_or_else(|| "user".to_string());
    if !matches!(source.as_str(), "user" | "agent") {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("unknown library.add source '{source}'"),
            "source must be 'user' or 'agent'",
        )
        .with_suggested_action("Pass source as 'user' or 'agent' to library.add."));
    }
    let (path, admission) = resolve_library_source(state, a.path, a.asset).await?;
    let item = run_blocking("library.add", move || {
        crate::library::add_from_path(
            &path,
            name,
            tags,
            folder,
            copy,
            &source,
            admission,
            crate::library::now_ms(),
        )
    })
    .await?;
    Ok(VerbResult::ok(json!({ "item": item })))
}

#[cfg(test)]
#[path = "library_handlers_tests.rs"]
mod source_tests;

/// library.relink{id,path} — repoint a missing linked item to the same media
/// bytes at a new path. Managed copies and different content are rejected.
pub(in crate::dispatch) async fn library_relink(args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        id: String,
        path: String,
    }
    let a: Args = parse_args(args)?;
    let item = run_blocking("library.relink", move || {
        crate::library::relink_from_path(&a.id, Path::new(&a.path))
    })
    .await?;
    Ok(VerbResult::ok(json!({ "item": item })))
}

/// library.list{type?, folder?, tag?, q?, sort?, collection?, ids?, offset?, limit?}
/// → one bounded page plus exact totals and stable whole-library navigation facets.
pub(in crate::dispatch) async fn library_list(args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize, Default)]
    struct Args {
        #[serde(rename = "type")]
        kind: Option<String>,
        folder: Option<String>,
        tag: Option<String>,
        q: Option<String>,
        sort: Option<String>,
        collection: Option<String>,
        ids: Option<Vec<String>>,
        offset: Option<usize>,
        limit: Option<usize>,
    }
    let a: Args = parse_args(args)?;
    let collection = a.collection.as_deref().unwrap_or("all");
    if !matches!(collection, "all" | "favorites" | "missing") {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("unknown library collection '{collection}'"),
            "collection must be 'all', 'favorites', or 'missing'",
        )
        .with_suggested_action(
            "Pass collection as 'all', 'favorites', or 'missing' to library.list.",
        ));
    }
    let offset = a.offset.unwrap_or(0);
    let limit = a
        .limit
        .unwrap_or(crate::library::LIBRARY_LIST_DEFAULT_LIMIT);
    if limit == 0 || limit > crate::library::LIBRARY_LIST_MAX_LIMIT {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!(
                "library.list limit must be between 1 and {}",
                crate::library::LIBRARY_LIST_MAX_LIMIT
            ),
            format!("the requested limit is {limit}"),
        )
        .with_suggested_action(format!(
            "Pass a limit from 1 through {} to library.list.",
            crate::library::LIBRARY_LIST_MAX_LIMIT
        )));
    }
    if a.ids
        .as_ref()
        .is_some_and(|ids| ids.len() > crate::library::LIBRARY_LIST_MAX_IDS)
    {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!(
                "library.list accepts at most {} exact ids",
                crate::library::LIBRARY_LIST_MAX_IDS
            ),
            format!(
                "the request contains {} exact ids",
                a.ids.as_ref().map_or(0, Vec::len)
            ),
        )
        .with_suggested_action(format!(
            "Split the ids into groups of at most {} and call library.list for each group.",
            crate::library::LIBRARY_LIST_MAX_IDS
        )));
    }
    let ids = a
        .ids
        .map(|ids| ids.into_iter().collect::<std::collections::HashSet<_>>());
    let sort = a.sort.as_deref().unwrap_or("added");
    // media_ok is COMPUTED for the requested page at read time (a stat on the resolved
    // source/blob — never a persisted flag, same doctrine as media.check):
    // a linked original that went missing reads honestly as false, so the UI
    // can show the kind glyph WITHOUT requesting a poster that can only 404
    // (each 404 is a console error line in the webview) and agents see dead
    // links in library.list instead of discovering them on use.
    let (items, folders, tags, total, next_offset) = crate::library::with_manifest(|m| {
        let blobs_dir = crate::userdata::library_blobs_dir();
        let mut matches = m.query_refs(
            a.kind.as_deref(),
            a.folder.as_deref(),
            a.tag.as_deref(),
            a.q.as_deref(),
            collection == "favorites",
            ids.as_ref(),
            sort,
        );
        // Missing is the only collection that must stat every candidate because
        // file existence itself defines membership. All other views stat only the
        // bounded page below.
        if collection == "missing" {
            matches.retain(|item| {
                crate::library::item_media_path_from_item(item, blobs_dir.as_deref()).is_none()
            });
        }
        let total = matches.len();
        let (start, end, next_offset) = crate::library::page_bounds(total, offset, limit);
        let items: Vec<Value> = matches[start..end]
            .iter()
            .copied()
            .map(|it| {
                let mut v = serde_json::to_value(it).unwrap_or_else(|_| json!({}));
                if let Some(obj) = v.as_object_mut() {
                    obj.insert(
                        "media_ok".to_string(),
                        json!(
                            crate::library::item_media_path_from_item(it, blobs_dir.as_deref())
                                .is_some()
                        ),
                    );
                }
                v
            })
            .collect();
        (items, m.folders.clone(), m.tag_facets(), total, next_offset)
    })?;
    Ok(VerbResult::ok(json!({
        "items": items,
        "folders": folders,
        "tags": tags,
        "total": total,
        "offset": offset,
        "limit": limit,
        "next_offset": next_offset
    })))
}
