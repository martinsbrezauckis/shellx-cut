//! Copy a saved raw recording through the existing export fence and job owner.

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use crate::dispatch::{parse_args, run_blocking_cancellable, snapshot};
use crate::output_paths::{
    authorized_export_read_roots, fence_output_path, OutputPath, OutputPathPolicy,
};
use crate::state::AppState;
use cut_core::{error_codes, CutError, VerbResult};
use serde_json::{json, Value};
use subtle::ConstantTimeEq;

const COPY_LIMIT_KEY: &str = "screen_record.copy_raw";
const RECEIPT_DOMAIN: &[u8] = b"shellx-cut-raw-recording-v1\0";

fn file_generation(birth_nanos: Option<i128>) -> std::io::Result<[u8; 13]> {
    const NANOS_PER_SECOND: i128 = 1_000_000_000;
    const BIRTH_TIME_TAG: u8 = 1;
    let timestamp =
        birth_nanos.ok_or_else(|| std::io::Error::other("the file has no usable creation time"))?;
    let seconds = i64::try_from(timestamp.div_euclid(NANOS_PER_SECOND))
        .map_err(|_| std::io::Error::other("file creation time is out of range"))?;
    let nanos = timestamp.rem_euclid(NANOS_PER_SECOND) as u32;
    let mut generation = [0; 13];
    generation[..8].copy_from_slice(&seconds.to_le_bytes());
    generation[8..12].copy_from_slice(&nanos.to_le_bytes());
    generation[12] = BIRTH_TIME_TAG;
    Ok(generation)
}

#[cfg(any(windows, test))]
fn windows_birth_time(
    filetime: u64,
    created: Option<std::time::SystemTime>,
) -> Option<std::time::SystemTime> {
    // Rust converts a zero FILETIME to a SystemTime even when Windows reports
    // that the filesystem does not support creation time.
    created.filter(|_| filetime != 0)
}

fn file_identity(file: &File) -> std::io::Result<[u8; 37]> {
    let mut identity = [0; 37];
    let metadata = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        identity[..8].copy_from_slice(&metadata.dev().to_le_bytes());
        identity[8..16].copy_from_slice(&metadata.ino().to_le_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{
            ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO,
        };
        let mut info = FILE_ID_INFO::default();
        // SAFETY: file owns the live handle and info is an initialized ABI buffer.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle() as _,
                FileIdInfo,
                std::ptr::addr_of_mut!(info).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if ok != 0 {
            identity[..8].copy_from_slice(&info.VolumeSerialNumber.to_le_bytes());
            identity[8..24].copy_from_slice(&info.FileId.Identifier);
        } else {
            let error = std::io::Error::last_os_error();
            if !matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED)
            ) {
                return Err(error);
            }
            // FAT and exFAT lack the 128-bit identifier used by NTFS and ReFS.
            let (volume, index, _) = cut_core::reparse::handle_identity(file)?;
            if index == u64::MAX {
                return Err(error);
            }
            identity[..8].copy_from_slice(&u64::from(volume).to_le_bytes());
            identity[8..16].copy_from_slice(&index.to_le_bytes());
        }
    }
    if identity[8..24].iter().all(|byte| *byte == 0) {
        return Err(std::io::Error::other("the file has no usable identifier"));
    }
    // Filesystems can recycle IDs. Require the opened file's birth time.
    let created = metadata.created().ok();
    #[cfg(windows)]
    let created = windows_birth_time(
        std::os::windows::fs::MetadataExt::creation_time(&metadata),
        created,
    );
    let birth_nanos = created.map(|time| {
        time.duration_since(std::time::UNIX_EPOCH).map_or_else(
            |error| -(error.duration().as_nanos() as i128),
            |time| time.as_nanos() as i128,
        )
    });
    identity[24..].copy_from_slice(&file_generation(birth_nanos)?);
    Ok(identity)
}

fn receipt_tag(key: &[u8; 32], project: &Path, identity: &[u8], digest: &str) -> [u8; 32] {
    let mut payload = Vec::with_capacity(identity.len() + digest.len());
    payload.extend_from_slice(identity);
    payload.extend_from_slice(digest.as_bytes());
    crate::jobs::installation_tag(
        key,
        RECEIPT_DOMAIN,
        project.as_os_str().as_encoded_bytes(),
        &payload,
    )
}

/// Record the identity and whole-file check of the output actually published by Stop.
pub(crate) fn record_saved_raw(
    state: &AppState,
    project_dir: &Path,
    output: &Path,
) -> Result<(), CutError> {
    let mut input = open_raw_recording(output)?;
    let digest = format!(
        "sha256:{}",
        crate::project_copy_source::full_open_file_digest(&mut input)?
    );
    let proof = file_identity(&input)
        .ok()
        .zip(crate::jobs::installation_key())
        .map(|(identity, key)| hex::encode(receipt_tag(&key, project_dir, &identity, &digest)));
    let record = state.jobs.create("raw_recording");
    state.jobs.finish(
        &record.job_id,
        json!({"path": output.display().to_string(), "sha256": digest, "file_check": proof}),
    );
    Ok(())
}

fn open_raw_recording(path: &Path) -> Result<File, CutError> {
    cut_core::store::open_plain_file(path).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "raw recording is not a plain file",
            "the saved recording could not be opened as an ordinary file",
        )
        .with_suggested_action(
            "Restore the original recording file, then call screen_record.copy_raw again.",
        )
    })
}

/// `source` is the successful Stop result's `raw_path`. Read authority is the
/// active project's existing export-read roots, never an arbitrary local file.
pub(crate) async fn screen_record_copy_raw(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        source: String,
        path: Option<String>,
        expected_origin_path_sha256: Option<String>,
    }
    let args: Args = parse_args(args)?;
    let _transition = state.project_transition.lock().await;
    crate::project_origin::admit(state, args.expected_origin_path_sha256.as_deref()).await?;
    let (_project, _edl, dir, _revision) = snapshot(state).await?;
    let source = resolve_saved_raw_source(&dir, &args.source)?;
    let mut input = open_raw_recording(&source)?;
    let identity = file_identity(&input).map_err(|_| missing_saved_file_check())?;
    let key = crate::jobs::installation_key();
    let saved_digests = state
        .jobs
        .list()
        .into_iter()
        .filter_map(|job| {
            (job.kind == "raw_recording" && job.state == crate::jobs::JobState::Done)
                .then_some(job.result?)
                .and_then(|result| {
                    let digest = result["sha256"].as_str()?;
                    let mut proof = [0; 32];
                    if !cut_core::store::is_exact_sha256(digest)
                        || hex::decode_to_slice(result["file_check"].as_str()?, &mut proof).is_err()
                    {
                        return None;
                    }
                    // Recovered job JSON is project-controlled. Match the installation
                    // proof against the already fenced handle without opening its path.
                    let expected = receipt_tag(key.as_ref()?, &dir, &identity, digest);
                    bool::from(expected.ct_eq(&proof)).then(|| digest.to_owned())
                })
        })
        .collect::<Vec<_>>();
    if saved_digests.is_empty() {
        return Err(missing_saved_file_check());
    }
    let expected = format!(
        "sha256:{}",
        crate::project_copy_source::full_open_file_digest(&mut input)?
    );
    if !saved_digests.contains(&expected) {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "This raw recording changed after it was saved",
            "The raw recording no longer matches the saved file check.",
        )
        .with_suggested_action("Save the raw recording again with Stop, then make its copy."));
    }
    input
        .rewind()
        .map_err(|error| io_error("rewind raw recording", error))?;
    let output = fence_output_path(
        &dir,
        args.path.as_deref(),
        "exports/raw_recording-copy.mp4",
        OutputPathPolicy::MP4,
    )?;
    if output.as_ref() == source || output.canonicalize().is_ok_and(|path| path == source) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "copy destination is the raw recording itself",
            "the destination is the same file as the source recording",
        )
        .with_suggested_action(
            "Pass a different path to screen_record.copy_raw so the source recording is kept.",
        ));
    }
    let path = output.display().to_string();
    let job = state.jobs.create("screen_record_copy_raw");
    let job_id = job.job_id.clone();
    let jobs = state.jobs.clone();
    let task_id = job_id.clone();
    let task_path = path.clone();
    state
        .jobs
        .spawn_limited(&job_id, COPY_LIMIT_KEY, 1, async move {
            let result = run_blocking_cancellable("screen_record.copy_raw", move |cancel| {
                copy_to_output(input, output, &expected, cancel)
            })
            .await;
            match result {
                Ok(bytes) => jobs.finish(&task_id, json!({"path": task_path, "bytes": bytes})),
                Err(error) => jobs.fail(&task_id, error),
            }
        });
    Ok(VerbResult::ok(
        json!({"job_id": job_id, "path": path, "status": "queued"}),
    ))
}

fn missing_saved_file_check() -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "This raw recording has no complete saved file check",
        "The saved raw recording has no complete file check.",
    )
    .with_suggested_action("Save the raw recording again with Stop, then make its copy.")
}

fn resolve_saved_raw_source(project_dir: &Path, requested: &str) -> Result<PathBuf, CutError> {
    let path = Path::new(requested);
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
    {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "raw source must be the absolute MP4 path returned by Stop",
            "the requested source is not an absolute MP4 path",
        )
        .with_suggested_action(
            "Pass raw_path from the screen_record.stop result as source to screen_record.copy_raw.",
        ));
    }
    for root in authorized_export_read_roots(project_dir) {
        if let Ok(source) = crate::screen_record::plain_existing_file_under_project(
            &root,
            requested,
            "saved raw recording",
            "pass screen_record.stop.raw_path from this project's authorized export folder",
        ) {
            return Ok(source);
        }
    }
    Err(CutError::new(
        error_codes::INVALID_ARGS,
        "raw source is outside this project's authorized export folders or is not a plain file",
        "the source is outside the open project's export folders or is not a regular file",
    )
    .with_suggested_action(
        "Pass raw_path from screen_record.stop for the open project to screen_record.copy_raw.",
    ))
}

fn copy_to_output(
    mut input: File,
    output: OutputPath,
    expected: &str,
    cancel: crate::jobs::JobCancellation,
) -> Result<u64, CutError> {
    let stage_dir = cut_media::PrivateStageDir::new()
        .map_err(|error| stage_or_publish_error("prepare private copy stage", error))?;
    let staged_path = stage_dir
        .reserve_named_file("raw-recording-copy.mp4")
        .map_err(|error| stage_or_publish_error("reserve private copy stage", error))?;
    let mut stage = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&staged_path)
        .map_err(|error| io_error("open private copy stage", error))?;
    let mut bytes = 0_u64;
    let mut buffer = [0_u8; 1024 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let count = input
            .read(&mut buffer)
            .map_err(|error| io_error("read raw recording", error))?;
        if count == 0 {
            break;
        }
        stage
            .write_all(&buffer[..count])
            .map_err(|error| io_error("write private copy stage", error))?;
        bytes += count as u64;
    }
    stage
        .flush()
        .and_then(|()| stage.sync_all())
        .map_err(|error| io_error("flush private copy stage", error))?;
    drop(stage);
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    let staged_hash = format!(
        "sha256:{}",
        crate::project_copy_source::full_file_digest(&staged_path)?
    );
    if staged_hash != expected {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "The raw recording changed while it was copied",
            "the copied recording no longer matches its saved file check",
        )
        .with_suggested_action("Save the raw recording again with Stop, then make its copy."));
    }
    cut_media::publish_staged_file(&staged_path, &output, false)
        .map_err(|error| stage_or_publish_error("publish raw recording copy", error))?;
    Ok(bytes)
}

fn stage_or_publish_error(action: &str, error: CutError) -> CutError {
    let cause = if action.contains("publish") {
        "The destination recording file could not be saved."
    } else {
        "The private staging folder could not be accessed."
    };
    CutError::new(&error.code, format!("could not {action}"), cause).with_suggested_action(
        "Check access and free space in the source and destination folders, then call screen_record.copy_raw again.",
    )
}

fn io_error(action: &str, _error: std::io::Error) -> CutError {
    CutError::new(
        error_codes::IO,
        format!("could not {action}"),
        "The recording folder could not be accessed.",
    )
    .with_suggested_action("Check access and free space in the source and destination folders, then call screen_record.copy_raw again.")
}

fn cancelled() -> CutError {
    CutError::new(
        "job_cancelled",
        "raw recording copy was canceled",
        "the destination was not published",
    )
    .with_suggested_action("Call screen_record.copy_raw again if you still want a copy.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::dispatch;
    use crate::jobs::JobState;
    use cut_core::Actor;
    use std::time::Duration;

    #[test]
    fn missing_birth_time_refuses_file_generation() {
        assert!(file_generation(None).is_err());
    }

    #[test]
    fn windows_zero_filetime_is_missing_birth_time() {
        let windows_epoch = std::time::UNIX_EPOCH - Duration::from_secs(11_644_473_600);
        assert_eq!(windows_birth_time(0, Some(windows_epoch)), None);
    }

    #[test]
    fn out_of_range_birth_times_refuse_file_generation() {
        let first = i128::from(i64::MIN) * 1_000_000_000;
        let end = (i128::from(i64::MAX) + 1) * 1_000_000_000;
        assert!(file_generation(Some(first - 1)).is_err());
        assert!(file_generation(Some(end)).is_err());
    }

    #[test]
    fn no_file_generation_uses_the_zero_generation_marker() {
        let epoch = file_generation(Some(0)).unwrap();
        assert_ne!(epoch, [0; 13]);
        let file = tempfile::tempfile().unwrap();
        assert_ne!(file_identity(&file).unwrap()[24..], [0; 13]);
    }

    async fn wait_copy(state: &AppState, job_id: &str) -> Value {
        for _ in 0..200 {
            let record = state.jobs.get(job_id).expect("raw copy job");
            match record.state {
                JobState::Done => return record.result.expect("copy result"),
                JobState::Failed => panic!("raw copy failed: {:?}", record.error),
                _ => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
        panic!("raw copy job did not finish")
    }

    #[test]
    fn copy_raw_is_fenced_collision_safe_and_byte_exact() {
        let _output_fixture = crate::output_paths::test_fixture::SessionOutputDirFixture::new();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let temp = tempfile::tempdir().unwrap();
            let project = temp.path().join("raw_copy.cutproj");
            let state = AppState::new();
            let created = dispatch(
                &state,
                "project.create",
                json!({"name":"raw_copy","dir":project}),
                Actor::system(),
            )
            .await;
            assert!(created.ok, "{:?}", created.error);
            let identity = dispatch(&state, "project.state", json!({}), Actor::system()).await;
            let origin = identity.result.unwrap()["project_identity"]["origin_path_sha256"]
                .as_str()
                .unwrap()
                .to_string();
            let source = project.join("exports/raw_recording.mp4");
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            std::fs::write(&source, b"raw recording bytes").unwrap();
            let missing = dispatch(
                &state, "screen_record.copy_raw",
                json!({"source": source, "expected_origin_path_sha256": origin}),
                Actor::system(),
            ).await;
            assert!(!missing.ok, "a folder path without a saved full check must fail");
            let claimed = state.jobs.create("raw_recording");
            state.jobs.finish(&claimed.job_id, json!({
                "path": source.display().to_string(),
                "sha256": format!("sha256:{}", crate::project_copy_source::full_file_digest(&source).unwrap()),
                "file_check": "0".repeat(64),
            }));
            let forged = dispatch(
                &state, "screen_record.copy_raw",
                json!({"source": source, "expected_origin_path_sha256": origin}),
                Actor::system(),
            ).await;
            assert!(!forged.ok, "a project job cannot manufacture a saved raw check");

            let project_dir = project.canonicalize().unwrap();
            let saved_path = source.canonicalize().unwrap();
            record_saved_raw(&state, &project_dir, &saved_path).unwrap();
            #[cfg(windows)]
            let source = {
                // Change only the physical spelling. The receipt still names the
                // same file, and a short TEMP can alias an ancestor as well.
                let intermediate = source.with_file_name("case-change.mp4");
                let renamed = source.with_file_name("Raw_Recording.mp4");
                std::fs::rename(&source, &intermediate).unwrap();
                std::fs::rename(&intermediate, &renamed).unwrap();
                assert_ne!(saved_path, renamed.canonicalize().unwrap());
                let self_copy = dispatch(
                    &state, "screen_record.copy_raw",
                    json!({"source": renamed, "path": source, "expected_origin_path_sha256": origin}),
                    Actor::system(),
                ).await;
                assert!(!self_copy.ok);
                assert!(self_copy.error.unwrap().message.contains("recording itself"));
                renamed
            };

            for (index, expected) in ["raw_recording-copy.mp4", "raw_recording-copy-2.mp4"]
                .into_iter()
                .enumerate()
            {
                if index == 1 {
                    let renamed = dispatch(
                        &state,
                        "project.rename",
                        json!({"name":"renamed raw copy"}),
                        Actor::system(),
                    )
                    .await;
                    assert!(renamed.ok, "{:?}", renamed.error);
                }
                let queued = dispatch(
                    &state,
                    "screen_record.copy_raw",
                    json!({"source": source,"expected_origin_path_sha256":origin}),
                    Actor::system(),
                )
                .await;
                assert!(queued.ok, "{:?}", queued.error);
                let response = queued.result.unwrap();
                let path = PathBuf::from(response["path"].as_str().unwrap());
                assert_eq!(path.file_name().unwrap(), expected);
                let done = wait_copy(&state, response["job_id"].as_str().unwrap()).await;
                assert_eq!(done["bytes"], 19);
                assert_eq!(std::fs::read(path).unwrap(), b"raw recording bytes");
            }
            assert_eq!(std::fs::read(&source).unwrap(), b"raw recording bytes");
            std::fs::write(&source, b"RAW recording bytes").unwrap();
            let changed = dispatch(
                &state,
                "screen_record.copy_raw",
                json!({"source": source, "expected_origin_path_sha256": origin}),
                Actor::system(),
            ).await;
            assert!(!changed.ok, "changed bytes must not be copied");
            let cause = changed.error.unwrap().cause;
            assert!(cause.contains("no longer matches"), "{cause}");
            // Replacing the source with byte-identical content does not preserve
            // the identity of the file that Stop actually checked.
            std::fs::rename(&source, source.with_file_name("original.mp4")).unwrap();
            std::fs::write(&source, b"raw recording bytes").unwrap();
            let replaced = dispatch(
                &state, "screen_record.copy_raw",
                json!({"source": source, "expected_origin_path_sha256": origin}),
                Actor::system(),
            ).await;
            assert!(!replaced.ok, "replacement file must not inherit the saved raw check");

            let outside = temp.path().join("unrelated.mp4");
            std::fs::write(&outside, b"unrelated").unwrap();
            let denied = dispatch(
                &state,
                "screen_record.copy_raw",
                json!({"source": outside}),
                Actor::system(),
            )
            .await;
            assert!(
                !denied.ok,
                "a path outside this project's exports must fail"
            );
            assert!(denied
                .error
                .as_ref()
                .unwrap()
                .suggested_action
                .as_deref()
                .unwrap()
                .contains("raw_path"));
            #[cfg(unix)]
            {
                let linked = project.join("exports/linked_raw.mp4");
                std::os::unix::fs::symlink(&outside, &linked).unwrap();
                let denied = dispatch(
                    &state,
                    "screen_record.copy_raw",
                    json!({"source": linked}),
                    Actor::system(),
                )
                .await;
                assert!(!denied.ok, "a linked source must fail even under exports");
            }
            let same = dispatch(
                &state,
                "screen_record.copy_raw",
                json!({"source": source, "path": source}),
                Actor::system(),
            )
            .await;
            assert!(!same.ok, "the source must not be its own destination");
        });
    }

    #[test]
    fn cancelled_copy_removes_private_stage_and_never_publishes() {
        let _output_fixture = crate::output_paths::test_fixture::SessionOutputDirFixture::new();
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("cancel.cutproj");
        std::fs::create_dir_all(&project).unwrap();
        let source = project.join("source.mp4");
        std::fs::write(&source, b"capture").unwrap();
        let output = fence_output_path(
            &project,
            None,
            "exports/raw_recording-copy.mp4",
            OutputPathPolicy::MP4,
        )
        .unwrap();
        let path = output.to_path_buf();
        let cancel = crate::jobs::JobCancellation::test_active();
        cancel.request_cancel();
        let error = copy_to_output(File::open(source).unwrap(), output, "sha256:unused", cancel)
            .unwrap_err();
        assert_eq!(error.code, "job_cancelled");
        assert!(!path.exists());
        assert!(std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".raw-recording-copy-")));
    }

    #[test]
    fn copy_stage_and_publish_failures_keep_paths_and_os_detail_out_of_job_reply() {
        const CHILD: &str = "CUT_RAW_COPY_FAIL_CHILD";
        const STAGE_MARKER: &str = "fx204-raw-copy-stage-marker";
        const PUBLISH_MARKER: &str = "fx204-raw-copy-publish-marker";

        if let Some(mode) = std::env::var_os(CHILD) {
            let mode = mode.to_string_lossy();
            let _output_fixture = crate::output_paths::test_fixture::SessionOutputDirFixture::new();
            let temp = tempfile::tempdir().unwrap();
            let project = temp.path().join("copy_fail.cutproj");
            let state = AppState::new();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            if mode == "stage" {
                runtime.block_on(async {
                    let created = dispatch(
                        &state,
                        "project.create",
                        json!({"name":"copy_fail","dir":project}),
                        Actor::system(),
                    )
                    .await;
                    assert!(created.ok, "{:?}", created.error);
                    let identity =
                        dispatch(&state, "project.state", json!({}), Actor::system()).await;
                    let origin = identity.result.unwrap()["project_identity"]["origin_path_sha256"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    let source = project.join("exports/raw_recording.mp4");
                    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
                    std::fs::write(&source, b"raw recording bytes").unwrap();
                    let project_dir = project.canonicalize().unwrap();
                    let saved_path = source.canonicalize().unwrap();
                    record_saved_raw(&state, &project_dir, &saved_path).unwrap();

                    let queued = dispatch(
                        &state,
                        "screen_record.copy_raw",
                        json!({"source": saved_path, "expected_origin_path_sha256": origin}),
                        Actor::system(),
                    )
                    .await;
                    assert!(queued.ok, "{:?}", queued.error);
                    let job_id = queued.result.unwrap()["job_id"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    let status = loop {
                        let reply = dispatch(
                            &state,
                            "jobs.status",
                            json!({"job_id": job_id, "expected_origin_path_sha256": origin}),
                            Actor::system(),
                        )
                        .await;
                        assert!(reply.ok, "{:?}", reply.error);
                        let res = reply.result.unwrap();
                        if res["state"] == "failed" {
                            break res;
                        }
                        assert_ne!(
                            res["state"], "done",
                            "staging failure unexpectedly succeeded"
                        );
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    };
                    assert_eq!(status["error"]["code"], error_codes::IO, "{status}");
                    let serialized = status.to_string();
                    assert!(
                        !serialized.contains(STAGE_MARKER)
                            && !serialized.contains("export-staging")
                            && !serialized.contains("os error")
                            && !serialized.contains("File exists")
                            && !serialized.contains("already exists"),
                        "jobs.status leaked staging error detail: {serialized}"
                    );
                });
            } else if mode == "publish" {
                std::fs::create_dir_all(&project).unwrap();
                let source = project.join("source.mp4");
                let bytes = b"capture";
                std::fs::write(&source, bytes).unwrap();
                let expected = format!(
                    "sha256:{}",
                    crate::project_copy_source::full_file_digest(&source).unwrap()
                );
                let missing_parent = project.join(PUBLISH_MARKER);
                std::fs::create_dir_all(&missing_parent).unwrap();
                let output = fence_output_path(
                    &project,
                    Some(missing_parent.join("copy.mp4").to_str().unwrap()),
                    "exports/raw_recording-copy.mp4",
                    OutputPathPolicy::MP4,
                )
                .unwrap();
                // Force publish_staged_file to fail with a path/OS error after fencing.
                #[cfg(unix)]
                std::fs::remove_dir_all(&missing_parent).unwrap();
                #[cfg(windows)]
                std::fs::create_dir(output.as_ref()).unwrap();

                let cancel = crate::jobs::JobCancellation::test_active();
                let error = copy_to_output(File::open(&source).unwrap(), output, &expected, cancel)
                    .unwrap_err();
                let expected_code = if cfg!(unix) {
                    error_codes::NOT_FOUND
                } else {
                    error_codes::IO
                };
                assert_eq!(error.code, expected_code, "{error:?}");
                let serialized = serde_json::to_string(&error).unwrap();
                assert!(
                    !serialized.contains(PUBLISH_MARKER)
                        && !serialized.contains("os error")
                        && !serialized.contains("No such file")
                        && !serialized.contains("cannot find"),
                    "copy_to_output leaked publish error detail: {serialized}"
                );
            } else {
                panic!("unexpected mode: {mode}");
            }
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        let stage_home = temp.path().join(STAGE_MARKER);
        std::fs::create_dir_all(&stage_home).unwrap();
        // Blocking <home>/export-staging with a plain file lets project.create
        // succeed while PrivateStageDir::new() fails with a path-bearing error.
        std::fs::write(stage_home.join("export-staging"), b"not a folder").unwrap();
        let ok_home = temp.path().join("ok-home");
        std::fs::create_dir_all(&ok_home).unwrap();

        for (mode, home) in [("stage", &stage_home), ("publish", &ok_home)] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "screen_record::raw_copy_job::tests::copy_stage_and_publish_failures_keep_paths_and_os_detail_out_of_job_reply",
                    "--nocapture",
                ])
                .env(CHILD, mode)
                .env("SHELLX_CUT_HOME", home)
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "mode={mode} failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
