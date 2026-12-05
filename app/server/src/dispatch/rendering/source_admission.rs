//! Admit each source that a render can read before consulting derived frames or
//! starting a decoder. The verdict belongs to this installation, not project data.

use super::*;
use std::collections::BTreeSet;

pub(in crate::dispatch) async fn admit_snapshot_sources(
    state: &AppState,
    project: &cut_core::Project,
    edl: &cut_core::Edl,
    dir: &Path,
) -> Result<(), CutError> {
    let mut ids: BTreeSet<&str> = edl
        .segments
        .iter()
        .filter_map(|segment| segment.asset.as_deref())
        .collect();
    for segment in &edl.segments {
        if segment.asset.is_some() {
            if let Some(cut_core::ClipMatte {
                mode: cut_core::MatteMode::Replace,
                bg: Some(cut_core::MatteBg::Asset { asset }),
                ..
            }) = segment.matte.as_ref()
            {
                ids.insert(asset);
            }
        }
    }
    // measured_for_reverse probes clips on every project video track, even
    // when a disabled track contributed no EDL segment. Admit those inputs
    // before that measurement runs.
    for track in &project.tracks {
        if track.kind == cut_core::TrackKind::Video {
            for clip in &track.clips {
                if let cut_core::Clip::Media(media) = clip {
                    ids.insert(&media.asset);
                }
            }
        }
    }
    // The current flattener bakes every nest before it returns the snapshot,
    // including nests not placed on the active timeline. Admit every source
    // it may read, including matte backgrounds.
    if project.has_nests() {
        for nest in &project.nests {
            for track in &nest.tracks {
                for clip in &track.clips {
                    if let cut_core::Clip::Media(media) = clip {
                        if media.nest.is_none() {
                            ids.insert(&media.asset);
                        }
                        if let Some(cut_core::ClipMatte {
                            mode: cut_core::MatteMode::Replace,
                            bg: Some(cut_core::MatteBg::Asset { asset }),
                            ..
                        }) = media.matte.as_ref()
                        {
                            ids.insert(asset);
                        }
                    }
                }
            }
        }
    }
    for id in ids {
        // A nest id is a synthetic baked asset introduced only after this
        // preflight. Its real source clips were collected from nest.tracks.
        if !project.assets.contains_key(id) && project.nest(id).is_some() {
            continue;
        }
        let asset = project.assets.get(id).ok_or_else(|| {
            CutError::new(
                error_codes::CONFLICT,
                format!("Source {id} is not available for this render"),
                format!("The timeline refers to asset {id}, but its source record is missing"),
            )
            .with_suggested_action(
                "Restore or relink the missing source in Assets, then try again.",
            )
        })?;
        if let Some(nest) = project.nest(id) {
            let expected_tag = crate::nest::expected_bake_tag(project, nest);
            admit_baked_nest(dir, asset, &expected_tag).await?;
            continue;
        }
        super::super::verified_asset_record(state, dir, &asset.path, &asset.hash).await?;
    }
    Ok(())
}

/// A flattened nest's `sha256:<tag>` is a render-input key, not the MP4's
/// byte hash. Admit only the exact engine-owned cache entry with its current
/// origin proof; the real clips inside every nest were checked above.
async fn admit_baked_nest(
    dir: &Path,
    asset: &cut_core::Asset,
    expected_tag: &str,
) -> Result<(), CutError> {
    let dir = dir.to_path_buf();
    let path_text = asset.path.clone();
    let hash = asset.hash.clone();
    let proxy = asset.proxy.clone();
    let expected_tag = expected_tag.to_owned();
    run_blocking("compound clip cache check", move || {
        let expected = dir.join("cache/nest").join(format!("{expected_tag}.mp4"));
        let path = PathBuf::from(&path_text);
        let namespace_ok = match (
            dir.canonicalize(),
            crate::output_paths::existing_plain_project_relative_dir(&dir, Path::new("cache/nest")),
            path.canonicalize(),
        ) {
            (Ok(root), Ok(_), Ok(real_path)) => {
                real_path == root.join("cache/nest").join(format!("{expected_tag}.mp4"))
                    && matches!(crate::userdata::state_home_contains(&real_path), Ok(false))
            }
            _ => false,
        };
        let trusted = hash == format!("sha256:{expected_tag}")
            && path == expected
            && namespace_ok
            && proxy.as_deref() == Some(path_text.as_str())
            && cut_core::store::plain_file_state(&path) == cut_core::store::PlainFileState::Plain
            && std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.len() > 0)
            && cut_media::cache_trust::trusted(&path);
        if trusted {
            Ok(())
        } else {
            Err(CutError::new(
                error_codes::CONFLICT,
                "The compound clip cache could not be verified",
                "its baked movie is missing, changed, or is not the engine's output for this nest",
            )
            .with_suggested_action(
                "Retry the preview or export to rebuild the compound clip cache.",
            ))
        }
    })
    .await
}

#[cfg(test)]
#[path = "source_admission_tests.rs"]
mod tests;
