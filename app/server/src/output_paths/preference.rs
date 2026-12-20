//! Serialize folder changes with their preconditions and persisted setting.
use super::*;

pub(super) fn replace(
    dir: &Option<PathBuf>,
    only_if_empty: bool,
    expected: Option<&str>,
) -> Result<bool, CutError> {
    let _ = chosen_session_output_dir(); // Finish the initial settings read before locking.
    #[cfg(not(test))]
    let lock = SESSION_OUTPUT_DIR.write();
    #[cfg(test)]
    let store = SESSION_OUTPUT_DIR.with(|slot| slot.borrow().clone());
    #[cfg(test)]
    let lock = store.lock();
    let mut current = lock.map_err(|_| {
        CutError::new(
            error_codes::CONFLICT,
            "could not update the export folder setting",
            "the export-folder state lock could not be acquired",
        )
        .with_suggested_action("Restart ShellX Cut, then try choosing the export folder again.")
    })?;
    if only_if_empty && current.is_some() {
        return Ok(false);
    }
    if let Some(expected) = expected {
        let saved = current.as_deref().and_then(Path::to_str);
        if saved != (!expected.is_empty()).then_some(expected)
            || current.is_some() != saved.is_some()
        {
            return Err(CutError::new(
                error_codes::CONFLICT,
                "The export folder changed.",
                "Another choice was made while the export folder was being updated.",
            )
            .with_suggested_action("Check the current folder before trying again."));
        }
    }
    #[cfg(not(test))]
    persist_saved_folder(saved_folder_file().as_deref(), dir.as_deref())?;
    current.clone_from(dir);
    Ok(true)
}

#[cfg(test)]
pub(crate) fn set_session_output_dir(dir: Option<PathBuf>) {
    if let Some(dir) = &dir {
        test_fixture::make_private(dir);
    }
    replace(&dir, false, None).unwrap();
}

#[cfg(test)]
#[tokio::test]
async fn stale_save_as_folder_restore_cannot_replace_or_clear_a_newer_choice() {
    let _fixture = test_fixture::SessionOutputDirFixture::new();
    let state = crate::state::AppState::new();
    let newer = tempfile::tempdir().unwrap();
    let previous = tempfile::tempdir().unwrap();
    let newer = newer.path().canonicalize().unwrap();
    let previous = previous.path().canonicalize().unwrap();
    set_session_output_dir(Some(newer.clone()));
    for request in [
        json!({"expected_dir": previous}),
        json!({"expected_dir": previous, "dir": previous}),
        json!({"expected_dir": "", "dir": previous}),
    ] {
        let err = project_set_output_dir(&state, request).await.unwrap_err();
        assert_eq!(err.code, error_codes::CONFLICT);
        assert_eq!(chosen_session_output_dir().as_ref(), Some(&newer));
    }
    project_set_output_dir(&state, json!({"expected_dir":newer}))
        .await
        .unwrap();
    assert!(chosen_session_output_dir().is_none());
}
