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
    if prepared.target.exists() {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "A portable copy with this name already exists",
            format!("a portable copy already exists at {}", prepared.target.display()),
        ).with_suggested_action(format!("Choose a different copy name or remove the existing copy at {}, then make the portable copy again.", prepared.target.display())));
    }
    let stage = create_stage(&prepared.destination, &prepared.name)?;
    let result = (|| {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let package_dir = stage.path.join(format!("{}.cutproj", prepared.name));
        let mut package_store = ProjectStore::create(&stage.path, &prepared.name, None)?;
        let media_dir = package_dir.join("media").join("sha256");
        fs::create_dir_all(&media_dir)?;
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
            fs::create_dir_all(final_path.parent().expect("package member parent"))?;
            let part = media_dir.join(format!(".package-{index:08}.part"));
            copy_source(first, &part, cancel)?;
            for duplicate in files.iter().skip(1) {
                verify_source(duplicate, Some(cancel))?;
            }
            record_recovery::publish_new_synced(&part, &final_path)?;
            progress(
                0.05 + ((index + 1) as f32 / total) * 0.70,
                format!("copied {}/{} media files", index + 1, groups.len()),
            );
        }

        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        progress(0.80, "writing portable project baseline".into());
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
        package_store.record_portable_snapshot(
            projected,
            "package.manifest.json",
            Actor::system(),
        )?;
        drop(package_store);
        // Empty derived-output roots are not cache content, but omitting them
        // keeps the published tree honest. ProjectStore::open recreates them.
        for dir in ["receipts", "proxies", "filmstrip"] {
            fs::remove_dir(package_dir.join(dir))?;
        }

        progress(0.88, "Checking files for the project copy".into());
        let manifest = package_manifest(&prepared, &package_dir)?;
        progress(0.89, "Prepared project copy checks".into());
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
        let manifest_sha256 = format!("sha256:{:x}", Sha256::digest(&manifest_bytes));
        write_new_synced(&package_dir.join("package.manifest.json"), &manifest_bytes)?;
        progress(0.90, "Saved project copy checks".into());
        verify_manifest_members(&package_dir, &manifest, cancel)?;
        progress(0.92, "Checked project copy files".into());
        sync_dir(&package_dir)?;
        sync_dir(&stage.path)?;
        progress(0.94, "synced portable package stage".into());
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        progress(0.96, "Saving the project copy".into());
        before_publish(&package_dir, &prepared.target)?;
        let mut warnings = Vec::new();
        if let Err(error) = sync_dir(&prepared.destination) {
            warnings.push(format!(
                "Saved project copy folder could not be synced: {error}"
            ));
        }
        if let Err(error) = fs::remove_dir(&stage.path) {
            warnings.push(format!(
                "Saved project copy left a temporary folder behind: {error}"
            ));
        }
        Ok(PublishedPackage {
            destination: prepared.target.to_string_lossy().into_owned(),
            manifest_sha256,
            source_revision: prepared.source.project_revision.clone(),
            file_count: manifest.totals.file_count,
            bytes: manifest.totals.bytes,
            warnings,
            recordings_not_carried: prepared.plan.recordings_not_carried.clone(),
        })
    })();
    if result.is_err() {
        cleanup_stage(&stage.path, &prepared.name);
    }
    result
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
    let guard = state.project.blocking_read();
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
