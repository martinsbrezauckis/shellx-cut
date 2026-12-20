//! Restore a received file into an ordinary, independently editable project.

use super::*;

const UNPACK_JOB_KIND: &str = "portable_package_unpack";

#[derive(serde::Deserialize)]
struct UnpackArgs {
    path: String,
    destination: String,
    name: String,
}

pub(in crate::dispatch) async fn project_package_unpack(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    let args: UnpackArgs = parse_args(args)?;
    validate_package_name(&args.name)?;
    let path = PathBuf::from(args.path);
    if !is_local_absolute(&path)
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cutpackage"))
    {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "Choose a Cut project package file.",
            "The selected item is not a local .cutpackage file.",
        )
        .with_suggested_action("Browse to the received .cutpackage file and choose it again."));
    }
    let destination =
        validate_destination(PathBuf::from(args.destination)).map_err(|_| unpack_save_error())?;
    check_project_destination(&destination)?;
    let target = destination.join(format!("{}.cutproj", args.name));
    if package_target_status(&target).map_err(|_| unpack_save_error())? == "occupied" {
        return Err(target_occupied());
    }
    // Opening a package works with no active project. Its job lives in the
    // current session and activates nothing until a caller uses project.open.
    let job = state.jobs.create(UNPACK_JOB_KIND);
    let jobs = state.jobs.clone();
    let job_id = job.job_id.clone();
    let target_for_job = target.clone();
    state
        .jobs
        .spawn_limited(&job.job_id, PACKAGE_JOB_KIND, 1, async move {
            jobs.progress(&job_id, 0.02, Some("Checking the project package".into()));
            let (activity, activity_rx) = PackageActivity::channel();
            let mut reporter = PackageProgressReporter::new(jobs.clone(), job_id.clone(), activity);
            let worker = run_blocking_cancellable("project.package_unpack", move |cancel| {
                unpack(
                    &path,
                    &destination,
                    &target_for_job,
                    &args.name,
                    &cancel,
                    |progress, message| {
                        reporter.report(progress, message.into());
                    },
                )
            });
            match await_bounded_package_work(
                PACKAGE_INACTIVITY_TIMEOUT,
                PACKAGE_MAX_TIMEOUT,
                activity_rx,
                worker,
            )
            .await
            {
                Ok(result) => jobs.finish(&job_id, result),
                Err(error) if error.code == "job_cancelled" => jobs.fail(
                    &job_id,
                    CutError::new(
                        "job_cancelled",
                        "Opening the project package was canceled.",
                        "The editable project was not saved.",
                    )
                    .with_suggested_action("Choose Open project package to try again."),
                ),
                Err(error) => jobs.fail(&job_id, error),
            }
        });
    Ok(VerbResult::ok(
        json!({"job_id": job.job_id, "target": target, "status": "queued"}),
    ))
}

fn unpack(
    path: &Path,
    destination: &Path,
    target: &Path,
    name: &str,
    cancel: &crate::jobs::JobCancellation,
    mut progress: impl FnMut(f32, &str),
) -> Result<Value, CutError> {
    let mut input = cut_core::store::open_plain_file(path).map_err(|_| {
        CutError::new(
            error_codes::NOT_FOUND,
            "Cut could not open the project package file.",
            "The selected file is missing, linked, or unreadable.",
        )
        .with_suggested_action("Choose a readable local copy of the package, then try again.")
    })?;
    let (mut header, bytes) = archive::read_header(&mut input)?;
    let needed = bytes
        .saturating_add(archive_disk_overhead(header.members.len()))
        .saturating_add(16 * 1024 * 1024);
    require_space(destination, needed)?;

    let stage = tempfile::Builder::new()
        .prefix(".cut-unpack-")
        .tempdir_in(destination)
        .map_err(|_| unpack_save_error())?;
    let mut store =
        ProjectStore::create(stage.path(), name, None).map_err(|_| unpack_save_error())?;
    let mut transferred = 0;
    archive::read_media(&mut input, &header, &store.dir, cancel, |count| {
        transferred += count;
        let fraction = transferred as f32 / bytes.max(1) as f32;
        progress(
            0.05 + fraction.clamp(0.0, 1.0) * 0.80,
            "Copying and verifying package media",
        );
    })?;
    progress(0.9, "Preparing the editable project");
    let receipt = json!({
        "schema": "shellx-cut/project-package-restore/1",
        "members": &header.members,
    });
    let receipt = serde_json::to_vec_pretty(&receipt).map_err(|_| unpack_save_error())?;
    write_new_synced(&store.dir.join("package.manifest.json"), &receipt)
        .map_err(|_| unpack_save_error())?;
    header.project.name = name.to_owned();
    store
        .record_portable_snapshot(header.project, "package.manifest.json", Actor::system())
        .map_err(|_| archive::invalid_archive())?;
    let directory = store.dir.clone();
    drop(store);
    sync_dir(&directory).map_err(|_| unpack_save_error())?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    publish_new_directory(&directory, target).map_err(|_| {
        if package_target_status(target).is_ok_and(|status| status == "occupied") {
            target_occupied()
        } else {
            unpack_save_error()
        }
    })?;
    let warnings = sync_dir(destination)
        .err()
        .map(|_| "Cut restored the project but could not confirm the destination was synced.");
    Ok(json!({"destination": target, "warnings": warnings.into_iter().collect::<Vec<_>>()}))
}

fn unpack_save_error() -> CutError {
    CutError::new(
        error_codes::IO,
        "Cut could not save the editable project.",
        "The selected destination could not be written.",
    )
    .with_suggested_action("Choose a writable folder with enough free space and try again.")
}

fn is_local_absolute(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        path.is_absolute()
            && matches!(path.components().next(), Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {
        path.is_absolute()
    }
}
