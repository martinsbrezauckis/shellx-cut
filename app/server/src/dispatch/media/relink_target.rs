//! Select and screen one relink target while the project transition is held.

use super::*;

pub(super) async fn select_and_screen(
    state: &AppState,
    asset_id: &str,
    path: Option<&str>,
    use_current_path: bool,
    expected_origin_path_sha256: Option<&str>,
) -> Result<PathBuf, CutError> {
    if use_current_path && expected_origin_path_sha256.is_none() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "Using the file already at this path needs the confirmed project",
            "use_current_path was requested without the project's origin identity",
        )
        .with_suggested_action("Refresh the open project and confirm Use the new file again."));
    }
    if path.is_some() == use_current_path {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "Choose one file to relink",
            "media.relink needs exactly one of path or use_current_path",
        )
        .with_suggested_action(
            "Pass path to choose a file, or use_current_path after confirming the changed source.",
        ));
    }
    crate::project_origin::admit(state, expected_origin_path_sha256)
        .await
        .map_err(|error| {
            if error.code == error_codes::CONFLICT {
                CutError::new(
                    error_codes::CONFLICT,
                    "The open project changed before this file could be relinked",
                    "the confirmed file action belongs to a different open project",
                )
                .with_suggested_action("Open the intended project and try Relink again.")
            } else {
                error
            }
        })?;

    let target = if use_current_path {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let asset = store.project.assets.get(asset_id).ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                format!("no asset '{asset_id}'"),
                "the confirmed asset is absent from the open project",
            )
            .with_suggested_action("Refresh Assets, then confirm the changed source again.")
        })?;
        asset_source_path(&store.dir, asset)
    } else {
        PathBuf::from(path.expect("target mode was validated"))
    };
    run_blocking("media.relink source", move || {
        let canonical = target.canonicalize().map_err(|_| {
            CutError::new(
                error_codes::NOT_FOUND,
                "The file to relink could not be opened",
                "the chosen source path is missing or cannot be resolved",
            )
            .with_suggested_action("Restore access to the file or choose another file with Relink.")
        })?;
        match crate::userdata::state_home_contains(&canonical) {
            Ok(false) => {}
            Ok(true) => {
                return Err(CutError::new(
                    error_codes::CONFLICT,
                    "Cut's private data cannot be used as project media",
                    "the chosen file is inside Cut's private data folder",
                )
                .with_suggested_action("Choose a media file outside Cut's data folder."));
            }
            Err(_) => {
                return Err(CutError::new(
                    error_codes::CONFLICT,
                    "The file to relink could not be checked",
                    "Cut could not confirm whether the chosen file is inside its private data folder",
                )
                .with_suggested_action("Check access to Cut's data folder, then try Relink again."));
            }
        }
        if cut_media::source_verdict::capture_regular_file_stat(&canonical).is_none() {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "The file to relink is not a readable media file",
                "the chosen source is not an ordinary readable file",
            )
            .with_suggested_action("Choose an ordinary media file with Relink."));
        }
        Ok(canonical)
    })
    .await
}
