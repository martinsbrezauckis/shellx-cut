struct PublishedPackage {
    destination: String,
    manifest_sha256: String,
    source_revision: String,
    file_count: usize,
    bytes: u64,
    warnings: Vec<String>,
    recordings_not_carried: Vec<RecordingNotCarried>,
}
fn publish_package(
    prepared: PreparedPackage,
    cancel: &crate::jobs::JobCancellation,
    mut progress: impl FnMut(f32, String),
    before_publish: impl FnOnce(&Path, &Path) -> Result<(), CutError>,
) -> Result<PublishedPackage, CutError> {
    // Check the complete plan before creating even the private stage. A bad
    // member must never reach create_dir_all or the no-replace publisher.
    for file in &prepared.files {
        if !is_manifest_member_path(&file.package_path) {
            return Err(CutError::new(
                error_codes::CONFLICT,
                "portable package contains an unsafe member path",
                file.package_path.clone(),
            )
            .with_suggested_action("rename or remove the source with the unsafe path, then call project.package_plan again"));
        }
    }
    ensure_plain_dir(&prepared.destination)?;
    if package_target_status(&prepared.target)? == "occupied" {
        return Err(target_occupied());
    }
    let file_package = prepared
        .target
        .extension()
        .is_some_and(|ext| ext == "cutpackage");
    if file_package {
        require_space(&prepared.destination, archive_required_space(&prepared))?;
    }
    let stage = create_stage(&prepared.destination, &prepared.name)?;
    #[cfg(test)]
    let package_name = prepared.name.clone();
    let mut report_progress = |fraction: f32, message: String| {
        #[cfg(test)]
        transition_gate::before_package_progress_step(&package_name);
        progress(fraction, message);
    };
    let result = (|| {
        #[cfg(test)]
        transition_gate::wait_if_package_stalled(&package_name);
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let package_dir = stage.path.join(format!("{}.cutproj", prepared.name));
        let mut package_store = ProjectStore::create(&stage.path, &prepared.name, None)
            .map_err(package_write_failure)?;
        let media_dir = package_dir.join("media").join("sha256");
        fs::create_dir_all(&media_dir).map_err(package_write_io_error)?;
        report_progress(0.04, "preparing project copy folder".into());
        let mut groups = BTreeMap::<String, Vec<&PackageSourceFile>>::new();
        for file in &prepared.files {
            groups
                .entry(file.package_path.clone())
                .or_default()
                .push(file);
        }
        let total = groups.len().max(1) as f32;
        for (index, (relative, files)) in groups.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            let first = files.first().expect("non-empty hash group");
            let final_path = package_dir.join(relative);
            fs::create_dir_all(final_path.parent().expect("package member parent"))
                .map_err(package_write_io_error)?;
            let part = media_dir.join(format!(".package-{index:08}.part"));
            let group_start = 0.05 + (index as f32 / total) * 0.70;
            let group_span = 0.70 / total;
            let group_total_bytes: u64 = files.iter().map(|file| file.bytes).sum::<u64>().max(1);
            let copy_message = format!("copying {}/{} media files", index + 1, groups.len());
            copy_source(first, &part, cancel, |copied| {
                let fraction = (copied as f32 / group_total_bytes as f32).clamp(0.0, 0.99);
                report_progress(group_start + fraction * group_span, copy_message.clone());
            })?;
            let mut verified_so_far = first.bytes;
            for duplicate in files.iter().skip(1) {
                let base = verified_so_far;
                verify_source_with_progress(duplicate, Some(cancel), |hashed| {
                    let fraction = ((base.saturating_add(hashed)) as f32
                        / group_total_bytes as f32)
                        .clamp(0.0, 0.99);
                    report_progress(group_start + fraction * group_span, copy_message.clone());
                })?;
                verified_so_far = verified_so_far.saturating_add(duplicate.bytes);
            }
            record_recovery::publish_new_synced(&part, &final_path)
                .map_err(package_write_io_error)?;
            report_progress(
                0.05 + ((index + 1) as f32 / total) * 0.70,
                format!("copied {}/{} media files", index + 1, groups.len()),
            );
        }

        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        report_progress(0.80, "writing portable project baseline".into());
        let mut projected = projected_project(
            &prepared.source.project,
            &prepared.source.project_dir,
            &prepared.files,
            &prepared.plan.recordings_not_carried,
            &prepared.name,
        )?;
        // `ProjectStore::create` uses the requested package name, so retain it
        // in the materialized baseline as well.
        projected.name = prepared.name.clone();
        if file_package {
            projected.checkpoints.clear();
        }
        package_store
            .record_portable_snapshot(projected.clone(), "package.manifest.json", Actor::system())
            .map_err(package_write_failure)?;
        drop(package_store);
        // Empty derived-output roots are not cache content, but omitting them
        // keeps the published tree honest. ProjectStore::open recreates them.
        for dir in ["receipts", "proxies", "filmstrip"] {
            fs::remove_dir(package_dir.join(dir)).map_err(package_write_io_error)?;
        }

        report_progress(0.88, "Checking files for the project copy".into());
        let manifest = package_manifest(&prepared, &package_dir).map_err(package_write_failure)?;
        report_progress(0.89, "Prepared project copy checks".into());
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
        let mut manifest_sha256 = format!("sha256:{:x}", Sha256::digest(&manifest_bytes));
        write_new_synced(&package_dir.join("package.manifest.json"), &manifest_bytes)
            .map_err(package_write_failure)?;
        report_progress(0.90, "Saved project copy checks".into());
        verify_manifest_members(&package_dir, &manifest, cancel, |fraction| {
            report_progress(
                0.90 + fraction.clamp(0.0, 0.99) * 0.02,
                "Checking files for the project copy".into(),
            );
        })
        .map_err(package_write_failure)?;
        report_progress(0.92, "Checked project copy files".into());
        sync_dir(&package_dir)?;
        sync_dir(&stage.path)?;
        let mut warnings = Vec::new();
        let mut file_count = manifest.totals.file_count;
        let mut bytes = manifest.totals.bytes;
        if file_package {
            let archive_file = tempfile::Builder::new()
                .prefix(".cut-package-")
                .tempfile_in(&stage.path)
                .map_err(|error| {
                    log_package_io_error(&error);
                    archive::save_error()
                })?;
            (manifest_sha256, file_count, bytes) = archive::write(
                archive_file.as_file(),
                &package_dir,
                projected,
                &manifest,
                cancel,
                |fraction| {
                    report_progress(
                        0.92 + fraction.clamp(0.0, 1.0) * 0.04,
                        "Writing and verifying the package file".into(),
                    );
                },
            )?;
            let archive_path = archive_file.into_temp_path();
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            report_progress(0.97, "Saving the project package".into());
            before_publish(&archive_path, &prepared.target).map_err(|error| {
                if package_target_status(&prepared.target).is_ok_and(|status| status == "occupied")
                {
                    target_occupied()
                } else if error.code == error_codes::IO {
                    archive::save_error()
                } else {
                    error
                }
            })?;
        } else {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            report_progress(0.96, "Saving the project copy".into());
            before_publish(&package_dir, &prepared.target).map_err(|error| {
                if package_target_status(&prepared.target).is_ok_and(|status| status == "occupied")
                {
                    target_occupied()
                } else {
                    package_write_failure(error)
                }
            })?;
        }
        if sync_dir(&prepared.destination).is_err() {
            warnings.push(
                "Cut saved the project copy but could not confirm the destination was synced."
                    .into(),
            );
        }
        if file_package {
            cleanup_stage(&stage.path, &prepared.name);
        }
        if stage.path.exists() && fs::remove_dir(&stage.path).is_err() {
            warnings
                .push("Cut saved the project copy but could not remove a temporary folder.".into());
        }
        Ok(PublishedPackage {
            destination: prepared.target.to_string_lossy().into_owned(),
            manifest_sha256,
            source_revision: prepared.source.project_revision.clone(),
            file_count,
            bytes,
            warnings,
            recordings_not_carried: prepared.plan.recordings_not_carried.clone(),
        })
    })();
    if result.is_err() {
        cleanup_stage(&stage.path, &prepared.name);
    }
    result
}

fn package_write_failure(error: CutError) -> CutError {
    if error.code == error_codes::IO {
        if tracing::Span::current()
            .metadata()
            .is_some_and(|metadata| metadata.name() == "project_package")
        {
            tracing::warn!(cut_error_code = %error.code, "project package I/O failure");
        }
        package_write_error()
    } else {
        error
    }
}
fn source_revision_then_publish(
    state: &AppState,
    expected_source: &PackageSourceSnapshot,
    cancel: &crate::jobs::JobCancellation,
    stage: &Path,
    target: &Path,
) -> Result<(), CutError> {
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    #[cfg(test)]
    let _publish_lock_guard = transition_gate::on_publish_lock_wait(target);
    let guard = state.project.blocking_read();
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let store = guard.as_ref().ok_or_else(|| {
        CutError::new(
            error_codes::CONFLICT,
            "The source project closed before its copy was saved",
            "The project copy was not saved",
        )
        .with_suggested_action("reopen the source project, call project.package_plan again, then retry project.package_create")
    })?;
    let actual = store.log.current_revision()?;
    let same_source = store.dir == expected_source.project_dir
        && path_free_project_identity(store)? == expected_source.project_identity;
    if same_source && actual.as_deref() == Some(expected_source.project_revision.as_str()) {
        // Keep the read guard through no-replace publication. A source edit
        // or project replacement cannot slip between the source check and the
        // destination commit.
        publish_new_directory(stage, target)
    } else {
        Err(CutError::new(
            error_codes::CONFLICT,
            "The source project changed before its copy was saved",
            "The source project no longer matches the previewed copy",
        )
        .with_suggested_action(
            "Call project.package_plan again, then make the project copy from its new plan",
        ))
    }
}

fn archive_required_space(prepared: &PreparedPackage) -> u64 {
    // The verified stage and the sendable file coexist until publication.
    prepared
        .plan
        .total_package_bytes
        .saturating_mul(2)
        .saturating_add(archive_disk_overhead(prepared.plan.unique_media_count).saturating_mul(2))
        .saturating_add(32 * 1024 * 1024)
}

fn archive_disk_overhead(members: usize) -> u64 {
    // Estimate space for allocation units and directories, as well as payloads.
    (members as u64).saturating_mul(16 * 1024)
}

fn require_space(destination: &Path, needed: u64) -> Result<(), CutError> {
    match fs2::available_space(destination) {
        Ok(available) if available >= needed => Ok(()),
        Ok(_) => Err(disk_space_error()),
        Err(_) => Err(CutError::new(
            error_codes::IO,
            "Cut could not check the destination's free space.",
            "The selected drive did not report how much space is available.",
        )
        .with_suggested_action("Choose a local destination with enough free space and try again.")),
    }
}

fn disk_space_error() -> CutError {
    CutError::new(
        error_codes::IO,
        "There is not enough free space for this project package.",
        "The selected folder has less free space than the package needs.",
    )
    .with_suggested_action(
        "Free up space on that drive or choose a destination with more free space.",
    )
}

fn target_occupied() -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "An item with that name already exists.",
        "Cut creates a new file or folder for the project package.",
    )
    .with_suggested_action("Choose a different name or a different destination folder.")
}
