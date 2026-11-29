fn copy_source(
    file: &PackageSourceFile,
    part: &Path,
    cancel: &crate::jobs::JobCancellation,
) -> Result<(), CutError> {
    if let Some((_, bytes)) = &file.rewritten {
        verify_source(file, Some(cancel))?;
        let mut output = OpenOptions::new().write(true).create_new(true).open(part)?;
        output.write_all(bytes)?;
        output.sync_all()?;
        return Ok(());
    }
    let mut input = open_plain_regular(&file.source)
        .map_err(|error| name_source_error(error, &file.source, &file.recorded_path))?;
    let before = file_stamp(&input.metadata().map_err(|error| name_source_error(source_unreadable(&file.source, &error), &file.source, &file.recorded_path))?);
    if before != file.stamp {
        return Err(source_changed(&file.recorded_path));
    }
    let mut output = OpenOptions::new().write(true).create_new(true).open(part)?;
    let (bytes, sha256) = stream_copy_sha256(&mut input, &mut output, cancel, &file.source, &file.recorded_path)?;
    output.sync_all()?;
    drop(output);
    let after = file_stamp(&input.metadata().map_err(|error| name_source_error(source_unreadable(&file.source, &error), &file.source, &file.recorded_path))?);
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
    let mut digest = Sha256::new();
    let mut bytes = 0u64;
    // Tokio blocking workers have a bounded native stack. Keeping the MiB
    // transfer buffer there can overflow the release server before the first
    // package manifest is published, so all package I/O buffers live on the
    // heap.
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        if cancel.is_some_and(crate::jobs::JobCancellation::is_cancelled) {
            return Err(cancelled());
        }
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes = bytes.saturating_add(read as u64);
        digest.update(&buffer[..read]);
    }
    Ok((bytes, format!("{:x}", digest.finalize())))
}
fn stream_copy_sha256(
    input: &mut File,
    output: &mut File,
    cancel: &crate::jobs::JobCancellation,
    source: &Path,
    recorded: &Path,
) -> Result<(u64, String), CutError> {
    let mut digest = Sha256::new();
    let mut bytes = 0u64;
    let mut buffer = vec![0u8; 1024 * 1024];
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
        output.write_all(&buffer[..read])?;
        bytes = bytes.saturating_add(read as u64);
        digest.update(&buffer[..read]);
    }
    Ok((bytes, format!("{:x}", digest.finalize())))
}

fn source_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "This file".into())
}

fn source_unreadable(path: &Path, error: &std::io::Error) -> CutError {
    CutError::new(
        error_codes::IO,
        format!("{} cannot be read.", source_name(path)),
        format!("{} could not be read: {error}", path.display()),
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
    let metadata = fs::symlink_metadata(path).map_err(|error| source_unreadable(path, &error))?;
    if !is_plain_regular(&metadata) {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!("{} is not a normal file.", source_name(path)),
            format!("{} is a link or is not a normal file", path.display()),
        ).with_suggested_action(format!("Restore a normal file at {}, then make the portable copy again.", path.display())));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|error| source_unreadable(path, &error))?;
    if !is_plain_regular(&file.metadata().map_err(|error| source_unreadable(path, &error))?) {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!("{} changed before the portable copy could read it.", source_name(path)),
            format!("{} stopped being a normal file before it could be read", path.display()),
        ).with_suggested_action(format!("Keep {} in place as a normal file, then make the portable copy again.", path.display())));
    }
    Ok(file)
}

fn ensure_not_state_source(path: &Path) -> Result<(), CutError> {
    match crate::userdata::state_home_contains(path) {
        Ok(false) => Ok(()),
        Ok(true) => Err(CutError::new(
            error_codes::CONFLICT,
            format!("{} is in Cut's private data folder and cannot be copied.", source_name(path)),
            format!("{} is in Cut's private data folder", path.display()),
        )
        .with_suggested_action(format!(
            "Relink or re-import the original media for {}, then make the portable copy again.",
            path.display()
        ))),
        Err(reason) => Err(CutError::new(
            error_codes::CONFLICT,
            format!("{} cannot be checked for copying.", source_name(path)),
            format!("{}: {reason}", path.display()),
        )
        .with_suggested_action("Check access to Cut's data folder, then make the portable copy again.")),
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
        format!("{} changed while making the project copy.", source_name(path)),
        path.display().to_string(),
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
