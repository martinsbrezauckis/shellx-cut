const PACKAGE_STREAM_BUFFER_BYTES: usize = 512 * 1024;

fn copy_source(
    file: &PackageSourceFile,
    part: &Path,
    cancel: &crate::jobs::JobCancellation,
    mut on_bytes: impl FnMut(u64),
) -> Result<(), CutError> {
    if let Some((_, bytes)) = &file.rewritten {
        verify_source_with_progress(file, Some(cancel), &mut on_bytes)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(part)
            .map_err(package_write_io_error)?;
        output.write_all(bytes).map_err(package_write_io_error)?;
        output.sync_all().map_err(package_write_io_error)?;
        on_bytes(bytes.len() as u64);
        return Ok(());
    }
    let mut input = open_plain_regular(&file.source)
        .map_err(|error| name_source_error(error, &file.source, &file.recorded_path))?;
    let before = file_stamp(&input.metadata().map_err(|error| {
        name_source_error(
            source_unreadable(&file.source, &error),
            &file.source,
            &file.recorded_path,
        )
    })?);
    if before != file.stamp {
        return Err(source_changed(&file.recorded_path));
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(part)
        .map_err(package_write_io_error)?;
    let (bytes, sha256) = stream_copy_sha256(
        &mut input,
        &mut output,
        cancel,
        &file.source,
        &file.recorded_path,
        on_bytes,
    )?;
    output.sync_all().map_err(package_write_io_error)?;
    drop(output);
    let after = file_stamp(&input.metadata().map_err(|error| {
        name_source_error(
            source_unreadable(&file.source, &error),
            &file.source,
            &file.recorded_path,
        )
    })?);
    if before != after || bytes != file.bytes || sha256 != file.sha256 {
        let _ = fs::remove_file(part);
        return Err(source_changed(&file.recorded_path));
    }
    Ok(())
}
fn stream_sha256(
    input: &mut File,
    cancel: Option<&crate::jobs::JobCancellation>,
) -> Result<(u64, String), CutError> {
    stream_sha256_with_progress(input, cancel, |_| {})
}
fn stream_sha256_with_progress(
    input: &mut File,
    cancel: Option<&crate::jobs::JobCancellation>,
    mut on_bytes: impl FnMut(u64),
) -> Result<(u64, String), CutError> {
    let mut digest = Sha256::new();
    let mut bytes = 0u64;
    // Tokio blocking workers have a bounded native stack. Keeping the transfer
    // buffer there can overflow the release server before the first package
    // manifest is published, so all package I/O buffers live on the heap.
    let mut buffer = vec![0u8; PACKAGE_STREAM_BUFFER_BYTES];
    loop {
        if cancel.is_some_and(crate::jobs::JobCancellation::is_cancelled) {
            return Err(cancelled());
        }
        let read = input.read(&mut buffer).map_err(package_read_error)?;
        if read == 0 {
            break;
        }
        bytes = bytes.saturating_add(read as u64);
        digest.update(&buffer[..read]);
        on_bytes(bytes);
    }
    Ok((bytes, format!("{:x}", digest.finalize())))
}
fn stream_copy_sha256(
    input: &mut File,
    output: &mut File,
    cancel: &crate::jobs::JobCancellation,
    source: &Path,
    recorded: &Path,
    mut on_bytes: impl FnMut(u64),
) -> Result<(u64, String), CutError> {
    let mut digest = Sha256::new();
    let mut bytes = 0u64;
    let mut buffer = vec![0u8; PACKAGE_STREAM_BUFFER_BYTES];
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let read = input.read(&mut buffer).map_err(|error| {
            name_source_error(source_unreadable(source, &error), source, recorded)
        })?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .map_err(package_write_io_error)?;
        bytes = bytes.saturating_add(read as u64);
        digest.update(&buffer[..read]);
        on_bytes(bytes);
    }
    Ok((bytes, format!("{:x}", digest.finalize())))
}

fn source_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "This file".into())
}

fn package_read_error(error: std::io::Error) -> CutError {
    use std::io::ErrorKind;
    log_package_io_error(&error);
    let (cause, action) = match error.kind() {
        ErrorKind::NotFound => (
            "the file or folder was not found",
            "Check that the folder exists, then try again.",
        ),
        ErrorKind::PermissionDenied => (
            "access was denied",
            "Choose a folder you can write to, then try again.",
        ),
        ErrorKind::StorageFull => ("the disk is full", "Free disk space, then try again."),
        ErrorKind::Other => (
            "an unexpected file error occurred",
            "Try again; report the failure if it continues.",
        ),
        _ => (
            "Cut could not read the file.",
            "Try again; report the failure if it continues.",
        ),
    };
    CutError::new(error_codes::IO, "File operation failed", cause).with_suggested_action(action)
}

fn source_unreadable(path: &Path, error: &std::io::Error) -> CutError {
    log_package_io_error(error);
    CutError::new(
        error_codes::IO,
        format!("{} cannot be read.", source_name(path)),
        format!("Cut could not read {}.", source_name(path)),
    )
    .with_suggested_action("Check access to this file, then make the portable copy again.")
}

fn name_source_error(mut error: CutError, source: &Path, recorded: &Path) -> CutError {
    if error.code != "job_cancelled" {
        let name = source_name(recorded);
        let original = source_name(source);
        if error.message.starts_with(&original) {
            error.message.replace_range(..original.len(), &name);
        } else if !error.message.starts_with(&name) {
            error.message = format!("{name}: {}", error.message);
        }
    }
    error
}

fn open_plain_regular(path: &Path) -> Result<File, CutError> {
    cut_core::store::open_plain_file(path).map_err(|status| {
        if status == cut_core::store::PlainFileState::NotPlain {
            CutError::new(
                error_codes::CONFLICT,
                format!("{} is not a normal file.", source_name(path)),
                "Cut copies ordinary files with a single name.",
            )
            .with_suggested_action("Relink the media to an ordinary file and make the copy again.")
        } else {
            CutError::new(
                error_codes::IO,
                format!("{} cannot be read.", source_name(path)),
                "The file is missing or unreadable.",
            )
            .with_suggested_action("Restore access to the file, then make the copy again.")
        }
    })
}

fn ensure_not_state_source(path: &Path) -> Result<(), CutError> {
    match crate::userdata::state_home_contains(path) {
        Ok(false) => Ok(()),
        Ok(true) => Err(CutError::new(
            error_codes::CONFLICT,
            format!(
                "{} is in Cut's private data folder and cannot be copied.",
                source_name(path)
            ),
            "The selected media is in Cut's private data folder.",
        )
        .with_suggested_action("Relink to the original media, then make the portable copy again.")),
        Err(_) => Err(CutError::new(
            error_codes::CONFLICT,
            format!("{} cannot be checked for copying.", source_name(path)),
            "Cut could not verify the location of its private data folder.",
        )
        .with_suggested_action(
            "Check access to Cut's data folder, then make the portable copy again.",
        )),
    }
}

fn file_stamp(metadata: &fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileStamp {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
    #[cfg(not(unix))]
    {
        FileStamp {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        }
    }
}

fn safe_extension(path: &Path) -> String {
    path.extension()
        .and_then(|extension| extension.to_str())
        .filter(|extension| {
            !extension.is_empty()
                && extension.len() <= 16
                && extension.chars().all(|ch| ch.is_ascii_alphanumeric())
        })
        .map(|extension| extension.to_ascii_lowercase())
        .unwrap_or_else(|| "bin".into())
}

fn source_changed(path: &Path) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        format!(
            "{} changed while making the project copy.",
            source_name(path)
        ),
        format!("{} no longer matches the copy preview.", source_name(path)),
    )
    .with_suggested_action(
        "Preview the project copy again with project.package_plan; no copy was saved",
    )
}

fn cancelled() -> CutError {
    CutError::new(
        "job_cancelled",
        "Making a project copy was canceled",
        "The project copy was not saved",
    )
    .with_suggested_action("when ready to make the copy, call project.package_plan again and start project.package_create")
}

fn hash_json(value: &impl Serialize) -> Result<String, CutError> {
    let value = serde_json::to_value(value)?;
    let bytes = serde_json::to_vec(&canonical_json(value))?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn canonical_json(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut pairs = object.into_iter().collect::<Vec<_>>();
            pairs.sort_by(|left, right| left.0.cmp(&right.0));
            Value::Object(
                pairs
                    .into_iter()
                    .map(|(key, value)| (key, canonical_json(value)))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(values.into_iter().map(canonical_json).collect()),
        other => other,
    }
}
