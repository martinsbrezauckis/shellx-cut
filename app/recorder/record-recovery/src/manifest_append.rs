//! Durable manifest line append with length restoration on partial/sync failure.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use crate::contract::ManifestError;
use crate::manifest::io;

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppendFault {
    WritePartialPayload,
    WriteNewline,
    SyncFile,
    SyncFileSecondHandle,
    SyncParent,
    FailWriteAndRestore,
    FailSyncAndRestore,
}

/// Append one record. `section` is the journal's write section: it is taken
/// BEFORE this call and dropped only when it returns, so `old_len`, the write,
/// the sync and any rollback to `old_len` all happen with no other writer.
pub(crate) fn append_bytes_checked(
    _section: crate::writer_fence::WriteSection,
    file: &mut File,
    manifest_path: &Path,
    bytes: &[u8],
    #[cfg(test)] fault: Option<AppendFault>,
) -> Result<(), (ManifestError, bool)> {
    let old_len = file
        .metadata()
        .map_err(|source| (io(manifest_path, source), false))?
        .len();
    #[cfg(test)]
    crate::writer_fence::hooks::in_write();

    let step_result = (|| -> Result<(), ManifestError> {
        #[cfg(test)]
        if matches!(
            fault,
            Some(AppendFault::WritePartialPayload | AppendFault::FailWriteAndRestore)
        ) {
            let half = (bytes.len() / 2).max(1).min(bytes.len());
            file.write_all(&bytes[..half])
                .map_err(|source| io(manifest_path, source))?;
            return Err(io(
                manifest_path,
                std::io::Error::other("injected payload write failure"),
            ));
        }
        file.write_all(bytes)
            .map_err(|source| io(manifest_path, source))?;
        #[cfg(test)]
        if matches!(fault, Some(AppendFault::WriteNewline)) {
            return Err(io(
                manifest_path,
                std::io::Error::other("injected newline write failure"),
            ));
        }
        file.write_all(b"\n")
            .map_err(|source| io(manifest_path, source))?;
        #[cfg(test)]
        if matches!(
            fault,
            Some(
                AppendFault::SyncFile
                    | AppendFault::SyncFileSecondHandle
                    | AppendFault::FailSyncAndRestore
            )
        ) {
            return Err(io(
                manifest_path,
                std::io::Error::other("injected file sync failure"),
            ));
        }
        file.sync_all()
            .map_err(|source| io(manifest_path, source))?;
        #[cfg(test)]
        if matches!(fault, Some(AppendFault::SyncParent)) {
            return Err(io(
                manifest_path,
                std::io::Error::other("injected parent sync failure"),
            ));
        }
        sync_parent(manifest_path)
    })();

    if let Err(err) = step_result {
        #[cfg(test)]
        crate::writer_fence::hooks::before_restore();
        #[cfg(test)]
        let restore_result = if matches!(
            fault,
            Some(AppendFault::FailWriteAndRestore | AppendFault::FailSyncAndRestore)
        ) {
            Err(std::io::Error::other("injected restore length failure"))
        } else {
            restore_file_length(
                file,
                manifest_path,
                old_len,
                matches!(fault, Some(AppendFault::SyncFileSecondHandle)),
            )
        };
        #[cfg(not(test))]
        let restore_result = restore_file_length(file, manifest_path, old_len);

        if let Err(restore_err) = restore_result {
            return Err((
                ManifestError::Invalid(format!(
                    "capture manifest write failed ({err}) and length could not be restored ({restore_err}); further writes are refused"
                )),
                true,
            ));
        }
        return Err((err, false));
    }
    Ok(())
}

fn restore_file_length(
    file: &File,
    #[cfg_attr(not(any(windows, test)), allow(unused_variables))] path: &Path,
    old_len: u64,
    #[cfg(test)] force_second_handle: bool,
) -> std::io::Result<()> {
    #[cfg(test)]
    if force_second_handle {
        let write_file = open_write_nofollow_for_restore(file, path)?;
        write_file.set_len(old_len)?;
        return write_file.sync_all();
    }
    match file.set_len(old_len) {
        Ok(()) => file.sync_all(),
        #[cfg(windows)]
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            let write_file = open_write_nofollow_for_restore(file, path)?;
            write_file.set_len(old_len)?;
            write_file.sync_all()
        }
        Err(err) => Err(err),
    }
}

#[cfg(any(windows, test))]
fn open_write_nofollow_for_restore(append_file: &File, path: &Path) -> std::io::Result<File> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "manifest path is not a local regular file",
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    let write_file = crate::single_name::open_windows_handle_nofollow(path, &options)?;
    #[cfg(not(windows))]
    let write_file = options.open(path)?;

    let write_meta = write_file.metadata()?;
    if !write_meta.file_type().is_file() || write_meta.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "opened manifest path is not a local regular file",
        ));
    }
    if !crate::has_single_name(&write_file)? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "manifest path is a hard link",
        ));
    }
    if !crate::single_name::same_open_file(append_file, &write_file)? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "manifest file was renamed or replaced before rollback",
        ));
    }
    Ok(write_file)
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> Result<(), ManifestError> {
    File::open(path.parent().unwrap_or(Path::new(".")))
        .and_then(|f| f.sync_all())
        .map_err(|source| io(path, source))
}

#[cfg(not(unix))]
fn sync_parent(_path: &Path) -> Result<(), ManifestError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::open_write_nofollow_for_restore;

    /// The rollback's second handle refuses a manifest that was renamed away
    /// and replaced: it never truncates the replacement.
    #[test]
    fn the_rollback_handle_refuses_a_renamed_and_replaced_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("capture.manifest.jsonl");
        std::fs::write(&path, b"one\n").unwrap();
        let held = std::fs::OpenOptions::new().read(true).open(&path).unwrap();
        std::fs::rename(&path, dir.path().join("renamed")).unwrap();
        std::fs::write(&path, b"replacement\n").unwrap();
        let error = open_write_nofollow_for_restore(&held, &path).unwrap_err();
        assert!(error.to_string().contains("renamed or replaced"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement\n");
    }
}
