struct StageDirectory {
    path: PathBuf,
}

fn log_package_io_error(error: &std::io::Error) {
    if tracing::Span::current().metadata().is_some_and(|metadata| {
        matches!(
            metadata.name(),
            "project_package" | "project_package_source"
        )
    }) {
        tracing::warn!(io_kind = ?error.kind(), native_code = ?error.raw_os_error(), "project package I/O failure");
    }
}

fn package_stage_io_error(error: std::io::Error) -> CutError {
    log_package_io_error(&error);
    package_stage_error()
}

fn package_write_io_error(error: std::io::Error) -> CutError {
    log_package_io_error(&error);
    package_write_error()
}

fn package_stage_error() -> CutError {
    CutError::new(
        error_codes::IO,
        "Cut could not prepare the project copy folder.",
        "The selected folder could not be written.",
    )
    .with_suggested_action("Choose a writable folder and make the project copy again.")
}

fn package_write_error() -> CutError {
    CutError::new(
        error_codes::IO,
        "Cut could not save the project copy.",
        "A project copy file could not be written.",
    )
    .with_suggested_action(
        "Choose a writable folder with enough free space and make the project copy again.",
    )
}

fn create_stage(parent: &Path, name: &str) -> Result<StageDirectory, CutError> {
    ensure_plain_dir(parent)?;
    for attempt in 0..PACKAGE_STAGE_ATTEMPTS {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let stage = parent.join(format!(
            ".{name}.package-{}-{nonce}-{attempt}.stage",
            std::process::id()
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        match builder.create(&stage) {
            Ok(()) => return Ok(StageDirectory { path: stage }),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(package_stage_io_error(error)),
        }
    }
    Err(CutError::new(
        error_codes::CONFLICT,
        "Could not prepare a folder for the portable copy",
        "several temporary folder names were already taken",
    )
    .with_suggested_action(
        "Make the portable copy again; if this repeats, report the chosen copy name.",
    ))
}

fn ensure_plain_dir(path: &Path) -> Result<(), CutError> {
    let metadata = fs::symlink_metadata(path).map_err(package_stage_io_error)?;
    if is_plain_dir(&metadata) {
        Ok(())
    } else {
        Err(CutError::new(
            error_codes::INVALID_ARGS,
            "The portable copy folder is not a normal local folder",
            "The selected location is linked or is not a folder.",
        )
        .with_suggested_action("Choose a normal local folder for the portable copy."))
    }
}

fn is_plain_dir(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_dir() && !metadata.file_type().is_symlink() && !is_reparse(metadata)
}

fn is_plain_regular(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_file() && !metadata.file_type().is_symlink() && !is_reparse(metadata)
}

/// Only a name-surrogate reparse point (symbolic link, junction) names
/// another entry; cloud placeholders and other reparse points do not.
fn is_reparse(metadata: &fs::Metadata) -> bool {
    cut_core::reparse::names_another_entry(metadata)
}

fn cleanup_stage(stage: &Path, name: &str) {
    if !stage_is_expected(stage, name) {
        return;
    }
    let _ = fs::remove_dir_all(stage);
}

fn stage_is_expected(stage: &Path, name: &str) -> bool {
    let Ok(entries) = fs::read_dir(stage) else {
        return false;
    };
    let expected = format!("{name}.cutproj");
    let entries = entries.collect::<Result<Vec<_>, _>>();
    let Ok(entries) = entries else {
        return false;
    };
    match entries.as_slice() {
        [] => true,
        [entry] if entry.file_name() == std::ffi::OsStr::new(&expected) => {
            fs::symlink_metadata(entry.path())
                .map(|metadata| is_plain_dir(&metadata) && package_tree_is_expected(&entry.path()))
                .unwrap_or(false)
        }
        _ => false,
    }
}

fn package_tree_is_expected(root: &Path) -> bool {
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            return false;
        };
        let accepted = match name.to_str() {
            Some("ops.jsonl" | "project.json" | "package.manifest.json") => {
                is_plain_regular(&metadata)
            }
            Some("receipts" | "proxies" | "filmstrip") => {
                is_plain_dir(&metadata)
                    && fs::read_dir(entry.path())
                        .map(|mut children| children.next().is_none())
                        .unwrap_or(false)
            }
            Some("media") => is_plain_dir(&metadata) && media_tree_is_expected(&entry.path()),
            Some("cache") => is_plain_dir(&metadata) && cache_tree_is_expected(&entry.path()),
            _ => false,
        };
        if !accepted {
            return false;
        }
    }
    true
}

fn cache_tree_is_expected(root: &Path) -> bool {
    let Ok(mut entries) = fs::read_dir(root) else {
        return false;
    };
    let Some(Ok(entry)) = entries.next() else {
        return false;
    };
    entries.next().is_none()
        && entry.file_name() == "screen_record"
        && fs::symlink_metadata(entry.path()).is_ok_and(|metadata| is_plain_dir(&metadata))
        && recording_tree_is_plain(&entry.path())
}

fn media_tree_is_expected(root: &Path) -> bool {
    let recordings = root.join("recordings");
    if recordings.exists() && !recording_tree_is_plain(&recordings) {
        return false;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    let entries = entries
        .filter(|entry| {
            entry
                .as_ref()
                .map_or(true, |e| e.file_name() != "recordings")
        })
        .collect::<Result<Vec<_>, _>>();
    let Ok(entries) = entries else {
        return false;
    };
    match entries.as_slice() {
        [entry] if entry.file_name() == "sha256" => fs::symlink_metadata(entry.path())
            .map(|metadata| {
                is_plain_dir(&metadata)
                    && fs::read_dir(entry.path())
                        .map(|children| {
                            children.flatten().all(|child| {
                                fs::symlink_metadata(child.path())
                                    .map(|metadata| {
                                        is_plain_regular(&metadata)
                                            && child
                                                .file_name()
                                                .to_str()
                                                .is_some_and(is_expected_media_stage_file)
                                    })
                                    .unwrap_or(false)
                            })
                        })
                        .unwrap_or(false)
            })
            .unwrap_or(false),
        _ => false,
    }
}

fn is_expected_media_stage_file(name: &str) -> bool {
    if name.starts_with(".package-") && name.ends_with(".part") {
        return true;
    }
    let Some((hash, extension)) = name.split_once('.') else {
        return false;
    };
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && !extension.is_empty()
        && extension.len() <= 16
        && extension.chars().all(|ch| ch.is_ascii_alphanumeric())
}

fn sync_dir(path: &Path) -> Result<(), CutError> {
    #[cfg(unix)]
    {
        File::open(path)
            .and_then(|directory| directory.sync_all())
            .map_err(package_write_io_error)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn publish_new_directory(stage: &Path, target: &Path) -> Result<(), CutError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    ensure_plain_dir(stage.parent().unwrap_or_else(|| Path::new(".")))?;
    ensure_plain_dir(target.parent().unwrap_or_else(|| Path::new(".")))?;
    let from = CString::new(stage.as_os_str().as_bytes()).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "A temporary copy path contains a hidden zero character",
            "The temporary copy path contains a hidden zero character.",
        )
        .with_suggested_action(
            "Choose a destination folder and copy name without hidden characters, then try again.",
        )
    })?;
    let to = CString::new(target.as_os_str().as_bytes()).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "The portable copy path contains a hidden zero character",
            "The selected copy path contains a hidden zero character.",
        )
        .with_suggested_action(
            "Choose a destination folder and copy name without hidden characters, then try again.",
        )
    })?;
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(package_write_io_error(std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn publish_new_directory(stage: &Path, target: &Path) -> Result<(), CutError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    ensure_plain_dir(stage.parent().unwrap_or_else(|| Path::new(".")))?;
    ensure_plain_dir(target.parent().unwrap_or_else(|| Path::new(".")))?;
    let from = CString::new(stage.as_os_str().as_bytes()).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "A temporary copy path contains a hidden zero character",
            "The temporary copy path contains a hidden zero character.",
        )
        .with_suggested_action(
            "Choose a destination folder and copy name without hidden characters, then try again.",
        )
    })?;
    let to = CString::new(target.as_os_str().as_bytes()).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "The portable copy path contains a hidden zero character",
            "The selected copy path contains a hidden zero character.",
        )
        .with_suggested_action(
            "Choose a destination folder and copy name without hidden characters, then try again.",
        )
    })?;
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result != 0 {
        return Err(package_write_io_error(std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn publish_new_directory(stage: &Path, target: &Path) -> Result<(), CutError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};

    ensure_plain_dir(stage.parent().unwrap_or_else(|| Path::new(".")))?;
    ensure_plain_dir(target.parent().unwrap_or_else(|| Path::new(".")))?;
    let from = stage
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let to = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    // SAFETY: the paths are nul-terminated UTF-16 buffers that remain alive
    // for the call. Omitting MOVEFILE_REPLACE_EXISTING is the no-clobber gate.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(package_write_io_error(std::io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn publish_new_directory(_stage: &Path, _target: &Path) -> Result<(), CutError> {
    Err(CutError::new(
        error_codes::UNIMPLEMENTED,
        "Portable copies cannot be finished on this system",
        "Cut has no verified no-replace directory primitive for this target",
    )
    .with_suggested_action("Make the portable copy on Linux, macOS, or Windows instead."))
}

#[cfg(all(test, unix))]
mod stage_failure_tests {
    use super::*;
    use crate::dispatch::dispatch;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn job_stage_creation_failure_uses_cut_text() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("copies");
        fs::create_dir(&destination).unwrap();
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name":"source", "dir":root.path().join("source.cutproj")}),
            Actor::system(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination,"name":"sendable"}),
            Actor::system(),
        )
        .await;
        assert!(plan.ok, "{:?}", plan.error);
        let plan_hash = plan.result.unwrap()["plan_hash"].clone();

        fs::set_permissions(&destination, fs::Permissions::from_mode(0o500)).unwrap();
        let result = dispatch(
            &state,
            "project.package_create",
            json!({"destination":destination,"name":"sendable","plan_hash":plan_hash}),
            Actor::system(),
        )
        .await;
        let terminal = if result.ok {
            let job_id = result.result.unwrap()["job_id"]
                .as_str()
                .unwrap()
                .to_owned();
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            loop {
                let job = state.jobs.get(&job_id).unwrap();
                if job.state == crate::jobs::JobState::Failed {
                    break job;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "package job did not fail"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        } else {
            fs::set_permissions(&destination, fs::Permissions::from_mode(0o700)).unwrap();
            panic!(
                "a readable destination should reach the package job: {:?}",
                result.error
            );
        };
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o700)).unwrap();
        let error = terminal.error.unwrap();
        assert_eq!(error.code, error_codes::IO);
        assert_eq!(
            error.message,
            "Cut could not prepare the project copy folder."
        );
        assert_eq!(error.cause, "The selected folder could not be written.");
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Choose a writable folder and make the project copy again.")
        );
        assert!(!destination.join("sendable.cutproj").exists());
    }
}
