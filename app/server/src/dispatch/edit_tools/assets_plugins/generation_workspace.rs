//! Generation scratch folders and project-owned pending sources.

use super::{media_remove, Actor, AppState};
use cut_core::CutError;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub(super) fn create(project: &Path, run_name: &str) -> Result<PathBuf, CutError> {
    let runs = crate::output_paths::ensure_plain_project_relative_dir(
        project,
        Path::new("cache/gen/runs"),
    )?;
    // The run folder is new for every run (item 140 sweep): its files are then
    // written in place, so an existing folder of that name is never reused.
    let run = runs.join(run_name);
    std::fs::create_dir(&run).map_err(|e| {
        CutError::new(
            cut_core::error_codes::IO,
            "The temporary folder for generation could not be created.",
            e.to_string(),
        )
        .with_suggested_action("retry the generation; a new run folder name is chosen each time")
    })?;
    Ok(run)
}

fn checked_placeholder(project: &Path, path: &Path) -> Result<PathBuf, String> {
    let root = crate::output_paths::existing_plain_project_relative_dir(
        project,
        Path::new("assets/placeholders"),
    )
    .map_err(|error| error.message)?;
    if !record_recovery::is_plain_regular_file(path).map_err(|error| error.to_string())? {
        return Err("placeholder source is no longer a regular file".into());
    }
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let source = path.canonicalize().map_err(|error| error.to_string())?;
    if source.parent() != Some(root.as_path()) {
        return Err("placeholder source escaped the project placeholder directory".into());
    }
    Ok(source)
}

pub(super) async fn remove_generation_placeholder(
    transition: tokio::sync::MutexGuard<'_, ()>,
    state: &AppState,
    project_dir: &Path,
    asset: &str,
    path: &Path,
    actor: Actor,
) -> (Value, Vec<String>) {
    if let Err(error) = super::require_generation_project(state, project_dir).await {
        return (json!({"removed": false, "error": error}), vec![]);
    }
    let generation = state.frame_generation();
    let _finish = crate::jobs::hold_cooperative_cancellation();
    match media_remove(
        state,
        json!({
            "asset": asset,
            "rationale": "remove replaced generated-media placeholder",
        }),
        actor,
    )
    .await
    {
        Ok(removed) if removed.ok => {
            let op_ids = removed.op_ids.unwrap_or_default();
            let owner = Some((state, generation));
            match unlink_checked(project_dir, path, owner, Some(transition)).await {
                Ok(()) => (json!({"removed": true, "source_deleted": true}), op_ids),
                Err(error) => (
                    json!({"removed": true, "source_deleted": false, "warning": error}),
                    op_ids,
                ),
            }
        }
        Ok(removed) => {
            let warning = removed
                .error
                .as_ref()
                .map(|error| error.message.as_str())
                .unwrap_or("placeholder asset cleanup failed");
            (
                json!({"removed": false, "warning": warning, "error": removed.error}),
                vec![],
            )
        }
        Err(error) => (
            json!({"removed": false, "warning": error.message, "error": error}),
            vec![],
        ),
    }
}

#[cfg(test)]
async fn unlink_placeholder(project: &Path, path: &Path) -> Result<(), String> {
    unlink_checked(project, path, None, None).await
}

async fn unlink_checked(
    project: &Path,
    path: &Path,
    owner: Option<(&AppState, u64)>,
    transition: Option<tokio::sync::MutexGuard<'_, ()>>,
) -> Result<(), String> {
    let source = checked_placeholder(project, path)?;
    let identity = same_file::Handle::from_path(&source).map_err(|error| error.to_string())?;
    // The edit is durable. A decoder may still need the old snapshot even
    // after its client disconnects. Never hold a transition across that wait
    // or contend with a project close waiting for this job to finish.
    let readers = owner.and_then(|(state, _)| state.pending_frame_reads.retire(&source));
    drop(transition);
    if let Some(readers) = readers {
        readers.closed().await;
    }

    // Windows thumbnail readers can briefly deny delete sharing. Retain the
    // existing retry budget, checking ownership again after every await.
    let mut retries = [10, 20, 40, 80, 100, 100, 150].into_iter();
    loop {
        let guard = if let Some((state, generation)) = owner {
            let guard = state.project.read().await;
            if state.frame_generation() != generation
                || !guard.as_ref().is_some_and(|store| {
                    store.dir == project
                        && !store
                            .project
                            .assets
                            .values()
                            .any(|a| Path::new(&a.path) == source)
                })
            {
                return Err("placeholder ownership changed during cleanup".into());
            }
            Some(guard)
        } else {
            None
        };
        if checked_placeholder(project, path)? != source
            || same_file::Handle::from_path(&source).map_err(|error| error.to_string())? != identity
        {
            return Err("placeholder source changed during cleanup".into());
        }
        let result = std::fs::remove_file(&source);
        drop(guard);
        if cfg!(windows) && matches!(&result, Err(error) if error.raw_os_error() == Some(32)) {
            if let Some(delay_ms) = retries.next() {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                continue;
            }
        }
        return result.map_err(|error| error.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending_image() -> (tempfile::TempDir, PathBuf) {
        let project = tempfile::tempdir().unwrap();
        let image = project.path().join("assets/placeholders/pending-test.png");
        std::fs::create_dir_all(image.parent().unwrap()).unwrap();
        std::fs::write(&image, b"pending").unwrap();
        (project, image)
    }

    #[tokio::test]
    async fn generation_placeholder_deletes_only_a_plain_direct_child() {
        let (project, image) = pending_image();
        let outside = project.path().join("keep.png");
        std::fs::write(&outside, b"keep").unwrap();
        assert!(unlink_placeholder(project.path(), &outside).await.is_err());
        assert_eq!(std::fs::read(outside).unwrap(), b"keep");
        unlink_placeholder(project.path(), &image).await.unwrap();
        assert!(!image.exists());
    }

    #[tokio::test]
    async fn generation_placeholder_rechecks_file_and_owner_after_reader_drain() {
        for replace_file in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let store = cut_core::ProjectStore::create(root.path(), "owner", None).unwrap();
            let project = store.dir.clone();
            let image = project.join("assets/placeholders/pending-test.png");
            std::fs::create_dir_all(image.parent().unwrap()).unwrap();
            std::fs::write(&image, b"original").unwrap();
            let state = AppState::new();
            *state.project.write().await = Some(store);
            let readers = state
                .pending_frame_reads
                .track(image.canonicalize().unwrap());
            let pin = readers.subscribe();
            let owner = Some((&state, state.frame_generation()));
            let transition = state.project_transition.lock().await;
            let (result, ()) = tokio::join!(biased;
                unlink_checked(&project, &image, owner, Some(transition)),
                async {
                    assert!(state.project_transition.try_lock().is_ok());
                    if replace_file {
                        std::fs::rename(&image, project.join("moved.png")).unwrap();
                        std::fs::write(&image, b"replaced").unwrap();
                    } else {
                        state.cancel_project_frames();
                    }
                    drop(pin);
                }
            );
            assert!(result.unwrap_err().contains("changed during cleanup"));
            let expected = if replace_file {
                b"replaced"
            } else {
                b"original"
            };
            assert_eq!(std::fs::read(image).unwrap(), expected);
        }
    }

    #[cfg(windows)]
    fn thumbnail_reader(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::File::options()
            .read(true)
            .share_mode(1)
            .open(path)
            .unwrap()
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn generation_placeholder_retries_until_the_reader_closes() {
        let (project, image) = pending_image();
        let reader = thumbnail_reader(&image);
        let (result, ()) = tokio::join!(biased;
            unlink_placeholder(project.path(), &image),
            async { drop(reader) },
        );
        result.unwrap();
        assert!(!image.exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn generation_placeholder_preserves_a_busy_or_replaced_source() {
        let (project, image) = pending_image();
        let reader = thumbnail_reader(&image);
        let error = unlink_placeholder(project.path(), &image)
            .await
            .unwrap_err();
        assert!(error.contains("os error 32"), "{error}");
        assert_eq!(std::fs::read(&image).unwrap(), b"pending");
        let (result, ()) = tokio::join!(biased;
            unlink_placeholder(project.path(), &image),
            async {
                drop(reader);
                std::fs::rename(&image, project.path().join("moved.png")).unwrap();
                std::fs::write(&image, b"replacement").unwrap();
            },
        );
        assert!(result.unwrap_err().contains("changed during cleanup"));
        assert_eq!(std::fs::read(image).unwrap(), b"replacement");
    }

    #[cfg(unix)]
    #[test]
    fn generation_workspace_refuses_imported_link_at_each_scratch_ancestor() {
        for linked in ["cache", "cache/gen", "cache/gen/runs"] {
            let project = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            let link = project.path().join(linked);
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(outside.path(), &link).unwrap();
            let error = create(project.path(), "owned-run").unwrap_err();
            assert_eq!(error.code, cut_core::error_codes::INVALID_ARGS);
            assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        }
    }

    /// Item 140 sweep: a run folder that already exists (a received project
    /// can carry one holding second names of outside files) is never reused.
    #[test]
    fn generation_workspace_never_reuses_an_existing_run_folder() {
        let project = tempfile::tempdir().unwrap();
        let outside = project.path().join("outside.txt");
        std::fs::write(&outside, "KEEP").unwrap();
        let planted = project.path().join("cache/gen/runs/owned-run");
        std::fs::create_dir_all(&planted).unwrap();
        std::fs::hard_link(&outside, planted.join("prompt.txt")).unwrap();
        let error = create(project.path(), "owned-run").unwrap_err();
        assert_eq!(error.code, cut_core::error_codes::IO);
        assert!(error.suggested_action.is_some());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "KEEP");
    }

    #[test]
    fn generation_workspace_preserves_plain_chain_and_registered_reference_copy() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.png");
        std::fs::write(&source, b"synthetic registered image").unwrap();
        let hash = cut_core::hash_file(&source).unwrap();
        let mut project = cut_core::Project::new("test", Default::default());
        let asset: cut_core::Asset = serde_json::from_value(serde_json::json!({
            "path": source,
            "hash": hash,
            "probe": {"kind": "image"}
        }))
        .unwrap();
        project.assets.insert("ref".into(), asset);
        let refs = crate::dispatch::generated_assets::resolve_generation_references(
            &project,
            &["ref".into()],
        )
        .unwrap();
        let workspace = create(root.path(), "owned-run").unwrap();
        assert_eq!(workspace, root.path().join("cache/gen/runs/owned-run"));
        let copied = crate::dispatch::generated_assets::copy_generation_references(
            &project,
            &refs,
            root.path(),
            &workspace,
            |_| false,
        )
        .unwrap();
        assert_eq!(
            copied,
            vec![workspace.join("reference-1.png").display().to_string()]
        );
        assert_eq!(cut_core::hash_file(Path::new(&copied[0])).unwrap(), hash);
        assert_eq!(
            create(root.path(), "next-run").unwrap(),
            root.path().join("cache/gen/runs/next-run")
        );
    }
}
