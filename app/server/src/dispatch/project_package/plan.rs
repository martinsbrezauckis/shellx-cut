#[cfg(test)]
async fn prepare(
    state: &AppState,
    destination: String,
    name: String,
    b5_receipt: Option<Value>,
) -> Result<PreparedPackage, CutError> {
    prepare_for_format(state, destination, name, b5_receipt, PackageFormat::Folder).await
}

async fn prepare_for_format(
    state: &AppState,
    destination: String,
    name: String,
    b5_receipt: Option<Value>,
    format: PackageFormat,
) -> Result<PreparedPackage, CutError> {
    validate_package_name(&name)?;
    let destination = validate_destination(PathBuf::from(destination))?;
    let extension = match format {
        PackageFormat::Folder => "cutproj",
        PackageFormat::File => "cutpackage",
    };
    let target = destination.join(format!("{name}.{extension}"));
    let snapshot = snapshot_source(state).await?;
    if format == PackageFormat::File {
        archive::check_supported_project(&snapshot.project)?;
    }
    let b5_receipt_sha256 = validate_b5_receipt(b5_receipt.as_ref(), &snapshot)?;
    let for_blocking = snapshot.clone();
    run_blocking("project.package_plan", move || {
        build_prepared(for_blocking, destination, target, name, b5_receipt_sha256)
    })
    .await
}

async fn snapshot_source(state: &AppState) -> Result<PackageSourceSnapshot, CutError> {
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let project_revision = store.log.current_revision()?.ok_or_else(|| {
        CutError::new(
            error_codes::CONFLICT,
            "Save the project before making a portable copy",
            "the open project has no saved version to copy",
        )
        .with_suggested_action("Save or reopen the project, then make the portable copy again.")
    })?;
    let ops = store.log.read_all()?;
    let current_b5_receipt = store.current_relink_receipt()?;
    if ops.iter().any(|op| {
        matches!(
            op.verb.as_str(),
            "motion.apply_import" | "motion.link.refresh" | "motion.link.relink"
        )
    }) {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "This project has external Motion links that cannot travel in a portable copy",
            "the project history contains links to external Motion files",
        )
        .with_suggested_action(
            "Use a project without external Motion links for this portable copy.",
        ));
    }
    Ok(PackageSourceSnapshot {
        project: store.project.clone(),
        project_dir: store.dir.clone(),
        project_identity: path_free_project_identity(store)?,
        project_revision,
        ops,
        current_b5_receipt,
        checking_assets: store
            .project
            .assets
            .keys()
            .filter(|id| state.jobs.media_digest_pending(id))
            .cloned()
            .collect(),
    })
}

fn build_prepared(
    source: PackageSourceSnapshot,
    destination: PathBuf,
    target: PathBuf,
    name: String,
    b5_receipt_sha256: Option<String>,
) -> Result<PreparedPackage, CutError> {
    build_prepared_with_recordings(
        source,
        destination,
        target,
        name,
        b5_receipt_sha256,
        add_recording_files,
    )
}

fn build_prepared_with_recordings(
    mut source: PackageSourceSnapshot,
    destination: PathBuf,
    target: PathBuf,
    name: String,
    b5_receipt_sha256: Option<String>,
    add_recordings: impl FnOnce(
        &PackageSourceSnapshot,
        &mut Vec<PackageSourceFile>,
    ) -> Vec<RecordingNotCarried>,
) -> Result<PreparedPackage, CutError> {
    super::edit_tools::capture_portable_overlays(
        &mut source.project,
        &source.project_dir,
        &source.ops,
    )?;
    let mut recording_files = Vec::new();
    let recordings_not_carried = add_recordings(&source, &mut recording_files);
    let referenced = referenced_asset_ids(&source.project, &recordings_not_carried)?;
    let choices = crate::project_copy_source::ProjectSourceChoices::load(&source.project_dir);
    let mut raw = Vec::with_capacity(referenced.len());
    for asset_id in referenced {
        let asset = source.project.assets.get(&asset_id).ok_or_else(|| {
            CutError::new(
                error_codes::CONFLICT,
                "The timeline uses media missing from this project",
                format!("asset '{asset_id}' is missing from this project"),
            ).with_suggested_action(format!("Reopen the project and try again; if asset '{asset_id}' is still missing, report that id."))
        })?;
        let span = tracing::info_span!("project_package_source", asset_id = %asset_id);
        let _source_span = span.enter();
        let (canonical, stamp, bytes, sha256) = inspect_asset_source(
            &choices,
            &source.project_dir,
            asset,
            source.checking_assets.contains(&asset_id),
        )?;
        raw.push((
            asset_id,
            canonical,
            PathBuf::from(&asset.path),
            stamp,
            bytes,
            sha256,
        ));
    }
    let mut extension_by_hash = BTreeMap::<String, String>::new();
    for (_, path, _, _, _, sha256) in &raw {
        extension_by_hash
            .entry(sha256.clone())
            .or_insert_with(|| safe_extension(path));
    }
    // A camera file is both a recording input and a project asset. Use its
    // single media member for both entries, including the rewritten plans.
    let recording_media_by_source = recording_files
        .iter()
        .filter(|file| file.package_path.starts_with("media/sha256/"))
        .map(|file| (&file.source, &file.package_path))
        .collect::<BTreeMap<_, _>>();
    let mut files = raw
        .into_iter()
        .map(
            |(asset_id, source_path, recorded_path, stamp, bytes, sha256)| PackageSourceFile {
                asset_id,
                package_path: recording_media_by_source
                    .get(&source_path)
                    .map(|path| (*path).to_string())
                    .unwrap_or_else(|| {
                        format!(
                            "media/sha256/{}.{}",
                            sha256,
                            extension_by_hash
                                .get(&sha256)
                                .expect("every exact hash has a selected extension")
                        )
                    }),
                source: source_path,
                recorded_path,
                stamp,
                bytes,
                sha256,
                rewritten: None,
            },
        )
        .collect::<Vec<_>>();
    files.extend(recording_files);
    let mut first_by_path = BTreeMap::<String, &PackageSourceFile>::new();
    for file in &files {
        first_by_path
            .entry(file.package_path.clone())
            .or_insert(file);
    }
    let total_source_bytes = files.iter().map(|file| file.stamp.len).sum();
    let total_package_bytes = first_by_path.values().map(|file| file.bytes).sum();
    let assets = files
        .iter()
        .map(|file| {
            Ok(PackagePlanAsset {
                asset: file.asset_id.clone(),
                source_path: file.source.to_str().ok_or_else(|| CutError::new(
                    error_codes::INVALID_ARGS,
                    "A media file name cannot be shown exactly",
                    format!("asset '{}' has a filename that cannot be shown as text", file.asset_id),
                ).with_suggested_action(format!("Rename the source file for asset '{}' using standard characters, then make the portable copy again.", file.asset_id)))?.to_owned(),
                bytes: file.bytes,
                sha256: format!("sha256:{}", file.sha256),
                package_path: file.package_path.clone(),
            })
        })
        .collect::<Result<Vec<_>, CutError>>()?;
    let plan = PackagePlan {
        schema: PACKAGE_PLAN_SCHEMA,
        project_identity: source.project_identity.clone(),
        project_revision: source.project_revision.clone(),
        destination: destination.to_string_lossy().into_owned(),
        name: name.clone(),
        target: target.to_string_lossy().into_owned(),
        target_status: package_target_status(&target)?,
        b5_receipt_sha256,
        assets,
        recordings_not_carried,
        total_source_bytes,
        total_package_bytes,
        source_file_count: files.len(),
        unique_media_count: first_by_path.len(),
        policy: PackagePlanPolicy {
            only_referenced_media: true,
            derived_cache: "excluded",
            offline_media: "refuse",
            collision: "refuse",
            publication: "atomic_no_replace_native",
        },
    };
    Ok(PreparedPackage {
        plan,
        source,
        destination,
        target,
        name,
        files,
    })
}

fn referenced_asset_ids(
    project: &Project,
    omitted: &[RecordingNotCarried],
) -> Result<BTreeSet<String>, CutError> {
    let mut result = BTreeSet::new();
    for take in &project.recordings {
        if omitted.iter().any(|entry| entry.take == take.id) {
            continue;
        }
        result.insert(take.asset.clone());
        if let Some(camera) = &take.camera_asset {
            result.insert(camera.clone());
        }
    }
    for reference in cut_core::asset_references::all(project) {
        result.insert(reference.asset.to_owned());
    }
    Ok(result)
}

fn validate_destination(destination: PathBuf) -> Result<PathBuf, CutError> {
    let metadata = fs::symlink_metadata(&destination).map_err(|_| {
        CutError::new(
            error_codes::NOT_FOUND,
            "The portable copy folder is unavailable",
            "The selected parent folder could not be accessed.",
        )
        .with_suggested_action(
            "Choose an existing folder you can access, then make the portable copy again.",
        )
    })?;
    if !is_plain_dir(&metadata) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "Choose a normal local folder for the portable copy",
            "The selected location is linked or is not a folder.",
        )
        .with_suggested_action("Choose a normal local folder for the portable copy."));
    }
    destination.canonicalize().map_err(|_| {
        CutError::new(
            error_codes::IO,
            "The portable copy folder is unavailable",
            "Cut could not check the location of the selected folder.",
        )
        .with_suggested_action("Choose an existing folder you can access, then try again.")
    })
}

/// Report a destination leaf as occupied whenever it exists in the directory
/// entry table. `Path::exists` follows links and would wrongly describe a
/// dangling symlink as free even though native no-replace publication refuses
/// that leaf. Inspection failures are not availability claims.
fn package_target_status(target: &Path) -> Result<&'static str, CutError> {
    match fs::symlink_metadata(target) {
        Ok(_) => Ok("occupied"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok("available"),
        Err(_) => Err(CutError::new(
            error_codes::IO,
            "portable package destination could not be inspected",
            "Cut could not check whether that name is available.",
        )
        .with_suggested_action(
            "resolve access to the selected destination folder, then preview the copy again",
        )),
    }
}

fn validate_package_name(name: &str) -> Result<(), CutError> {
    let valid = !name.is_empty()
        && name.len() <= 80
        && !name.ends_with('.')
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '-' | '_'));
    if valid {
        Ok(())
    } else {
        Err(CutError::new(
            error_codes::INVALID_ARGS,
            "portable package name is not cross-platform safe",
            "the name is empty, too long, ends in a dot, or contains a character unsafe on another system",
        ).with_suggested_action("Choose a package name of 1 to 80 ASCII letters, digits, spaces, hyphens, or underscores; do not end it with a dot."))
    }
}

fn source_path(project_dir: &Path, value: &str) -> PathBuf {
    let value = PathBuf::from(value);
    if value.is_absolute() {
        value
    } else {
        project_dir.join(value)
    }
}

fn inspect_source(path: &Path) -> Result<(PathBuf, FileStamp, u64, String), CutError> {
    let canonical = path.canonicalize().map_err(|error| {
        log_package_io_error(&error);
        let name = source_name(path);
        CutError::new(
            error_codes::NOT_FOUND,
            format!("{name} is not where it was."),
            format!("{name} could not be opened."),
        )
        .with_suggested_action(format!(
            "Restore access to {name}, then make the portable copy again."
        ))
    })?;
    ensure_not_state_source(&canonical)?;
    let mut file = open_plain_regular(&canonical)?;
    let before = file_stamp(&file.metadata().map_err(package_read_error)?);
    let (bytes, sha256) = stream_sha256(&mut file, None)?;
    let after = file_stamp(&file.metadata().map_err(package_read_error)?);
    if before != after {
        return Err(source_changed(&canonical));
    }
    Ok((canonical, after, bytes, sha256))
}

fn inspect_asset_source(
    choices: &crate::project_copy_source::ProjectSourceChoices,
    project_dir: &Path,
    asset: &cut_core::Asset,
    checking_now: bool,
) -> Result<(PathBuf, FileStamp, u64, String), CutError> {
    let admitted = crate::project_copy_source::admit_for_package(
        choices,
        project_dir,
        &asset.path,
        &asset.hash,
        asset.full_file_digest.as_deref(),
        checking_now,
    )?;
    let inspected = inspect_source(&admitted.canonical)
        .map_err(|error| name_source_error(error, &admitted.canonical, Path::new(&asset.path)))?;
    admitted.verify_with_full_digest(&inspected.3)?;
    Ok(inspected)
}

fn verify_source_with_progress(
    file: &PackageSourceFile,
    cancel: Option<&crate::jobs::JobCancellation>,
    on_bytes: impl FnMut(u64),
) -> Result<(), CutError> {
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
    let (bytes, sha256) = stream_sha256_with_progress(&mut input, cancel, on_bytes)
        .map_err(|error| name_source_error(error, &file.source, &file.recorded_path))?;
    let after = file_stamp(&input.metadata().map_err(|error| {
        name_source_error(
            source_unreadable(&file.source, &error),
            &file.source,
            &file.recorded_path,
        )
    })?);
    let expected_hash = file
        .rewritten
        .as_ref()
        .map_or(file.sha256.as_str(), |(hash, _)| hash.as_str());
    if before != after || bytes != file.stamp.len || sha256 != expected_hash {
        return Err(source_changed(&file.recorded_path));
    }
    Ok(())
}
