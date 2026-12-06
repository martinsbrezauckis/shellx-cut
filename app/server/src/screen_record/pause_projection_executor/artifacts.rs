use super::types::{
    source_spans, PauseProjectionArtifactVerifier, ProjectionMediaFacts,
    StagedPauseProjectionSource, VerifiedPauseProjectionSource,
};
use cut_core::{error_codes, CutError};
use record_recovery::{
    is_plain_dir, is_plain_regular_file, is_windows_device_name, FrameGridStitchPlan,
    PrivateStaging, RecordingSessionJournal, RecordingStream, RunAwareStitchPlan,
};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
const KEEP_AND_REPORT: &str =
    "Keep the recording folder and report this message to support before trying recovery again.";
const RESTORE_VIDEO: &str = "Keep the recording folder and restore the original video from a matching backup, or report this message to support.";
const CHECK_ACCESS: &str =
    "Check access and free space in the recording folder, then try recovery again.";
pub(super) fn verify_sources<V>(
    capture_dir: &Path,
    journal: &RecordingSessionJournal,
    plan: &RunAwareStitchPlan,
    verifier: &V,
) -> Result<Vec<VerifiedPauseProjectionSource>, CutError>
where
    V: PauseProjectionArtifactVerifier,
{
    if !is_plain_dir(capture_dir).map_err(source_error)? {
        return Err(invalid(
            "the recording folder is not local",
            KEEP_AND_REPORT,
        ));
    }
    source_spans(plan)
        .map(
            |(
                run_sequence,
                checkpoint_sequence,
                artifact,
                expected_sha256,
                expected_duration_ms,
            )| {
                let fragment = journal
                    .sealed_runs()
                    .iter()
                    .find(|run| run.sequence == run_sequence)
                    .and_then(|run| {
                        run.fragments.iter().find(|fragment| {
                            fragment.stream == RecordingStream::ScreenVideo
                                && fragment.checkpoint_sequence == Some(checkpoint_sequence)
                                && fragment.artifact == artifact
                        })
                    })
                    .ok_or_else(|| {
                        invalid("the recorded video part is missing from the saved recording information", KEEP_AND_REPORT)
                    })?;
                let path = contained_artifact(capture_dir, artifact)?;
                let metadata = open_read_nofollow(&path)
                    .and_then(|file| file.metadata().map_err(source_error))?;
                if fragment.sha256 != expected_sha256
                    || fragment.facts.media_duration_ms != expected_duration_ms
                    || metadata.len() != fragment.bytes
                    || sha256(&path)? != fragment.sha256
                {
                    return Err(invalid(
                        "the video differs from its saved information",
                        RESTORE_VIDEO
                    ));
                }
                let actual = verifier.verify(&path)?;
                match_media_facts(expected_duration_ms, &fragment.facts, actual)?;
                Ok(VerifiedPauseProjectionSource {
                    run_sequence,
                    checkpoint_sequence,
                    path,
                    bytes: fragment.bytes,
                    sha256: fragment.sha256.clone(),
                    duration_ms: fragment.facts.media_duration_ms,
                    decoded_video_frames: actual.decoded_video_frames,
                    avg_frame_rate: actual.avg_frame_rate,
                    r_frame_rate: actual.r_frame_rate,
                })
            },
        )
        .collect()
}
pub(super) fn validate_staged_source(
    path: &Path,
    staged: StagedPauseProjectionSource,
    actual: ProjectionMediaFacts,
    expected_duration_ms: u64,
) -> Result<(), CutError> {
    if staged.duration_ms != expected_duration_ms
        || actual.duration_ms != expected_duration_ms
        || actual.has_audio
    {
        return Err(invalid(
            "the prepared video duration or audio differs",
            KEEP_AND_REPORT,
        ));
    }
    let metadata =
        open_read_nofollow(path).and_then(|file| file.metadata().map_err(source_error))?;
    if !is_plain_regular_file(path).map_err(source_error)? || metadata.len() == 0 {
        return Err(invalid(
            "the prepared video is empty or not a regular file",
            CHECK_ACCESS,
        ));
    }
    Ok(())
}
/// Copy verified sources to a private stage; check hash and size on the open
/// source so a path replacement cannot change the media being assembled.
pub(super) fn snapshot_sources(
    capture_dir: &Path,
    sources: &[VerifiedPauseProjectionSource],
) -> Result<Vec<PrivateStaging>, CutError> {
    sources
        .iter()
        .enumerate()
        .map(|(index, source)| snapshot_source(capture_dir, index, source))
        .collect()
}
pub(super) fn validate_frame_grid_staged_source(
    path: &Path,
    actual: ProjectionMediaFacts,
    grid: &FrameGridStitchPlan,
) -> Result<(), CutError> {
    let expected_duration_ms = rounded_duration_ms(grid)?;
    if actual.has_audio
        || actual.decoded_video_frames != grid.output_frame_count
        || actual.avg_frame_rate != Some(grid.output_frame_rate)
        || actual.r_frame_rate != Some(grid.output_frame_rate)
        || actual.duration_ms != expected_duration_ms
    {
        return Err(invalid(
            "the prepared video differs from the recording",
            KEEP_AND_REPORT,
        ));
    }
    let metadata =
        open_read_nofollow(path).and_then(|file| file.metadata().map_err(source_error))?;
    if !is_plain_regular_file(path).map_err(source_error)? || metadata.len() == 0 {
        return Err(invalid(
            "the prepared video is empty or not a regular file",
            CHECK_ACCESS,
        ));
    }
    Ok(())
}
fn contained_artifact(capture_dir: &Path, artifact: &str) -> Result<PathBuf, CutError> {
    let mut path = capture_dir.to_path_buf();
    let components = Path::new(artifact).components().collect::<Vec<_>>();
    if components.is_empty()
        || components.iter().any(|component| match component {
            Component::Normal(name) => name.to_str().is_some_and(is_windows_device_name),
            _ => true,
        })
    {
        return Err(invalid(
            "the video location is not a relative path",
            KEEP_AND_REPORT,
        ));
    }
    for (index, component) in components.iter().enumerate() {
        let Component::Normal(component) = component else {
            unreachable!()
        };
        path.push(component);
        let local = if index + 1 == components.len() {
            is_plain_regular_file(&path).map_err(source_error)?
        } else {
            is_plain_dir(&path).map_err(source_error)?
        };
        if !local {
            return Err(invalid(
                "the video file or its folder is missing or linked",
                RESTORE_VIDEO,
            ));
        }
    }
    Ok(path)
}
fn snapshot_source(
    capture_dir: &Path,
    index: usize,
    source: &VerifiedPauseProjectionSource,
) -> Result<PrivateStaging, CutError> {
    if source.path.parent() != Some(capture_dir) && !source.path.starts_with(capture_dir) {
        return Err(invalid(
            "the video file is outside its recording folder",
            KEEP_AND_REPORT,
        ));
    }
    let stage = PrivateStaging::create(capture_dir, "pause-source-input", "input.mp4").map_err(
        |error| {
            invalid(
                format!("video part {index} could not be prepared: {error}"),
                CHECK_ACCESS,
            )
        },
    )?;
    let mut input = open_read_nofollow(source.path())?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(stage.path())
        .map_err(source_error)?;
    let mut digest = Sha256::new();
    let mut bytes = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer).map_err(source_error)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
        output.write_all(&buffer[..read]).map_err(source_error)?;
        bytes = bytes
            .checked_add(
                u64::try_from(read)
                    .map_err(|_| invalid("the video is too large to count", KEEP_AND_REPORT))?,
            )
            .ok_or_else(|| invalid("the video is too large to count", KEEP_AND_REPORT))?;
    }
    output.sync_all().map_err(source_error)?;
    if bytes != source.bytes || format!("{:x}", digest.finalize()) != source.sha256 {
        return Err(invalid(
            "the video changed during preparation",
            RESTORE_VIDEO,
        ));
    }
    Ok(stage)
}
fn match_media_facts(
    expected_duration_ms: u64,
    expected: &record_recovery::StreamFragmentFacts,
    actual: ProjectionMediaFacts,
) -> Result<(), CutError> {
    if actual.has_audio
        || actual.duration_ms != expected_duration_ms
        || expected.decoded_video_frames != Some(actual.decoded_video_frames)
        || expected
            .avg_frame_rate
            .is_some_and(|rate| actual.avg_frame_rate != Some(rate))
        || expected
            .r_frame_rate
            .is_some_and(|rate| actual.r_frame_rate != Some(rate))
    {
        return Err(invalid(
            "the video differs from its saved information",
            RESTORE_VIDEO,
        ));
    }
    Ok(())
}
fn rounded_duration_ms(grid: &FrameGridStitchPlan) -> Result<u64, CutError> {
    let numerator = u128::from(grid.expected_duration_ms.numerator);
    let denominator = u128::from(grid.expected_duration_ms.denominator);
    let rounded = numerator.checked_add(denominator / 2).ok_or_else(|| {
        invalid(
            "the video duration exceeds the supported range",
            KEEP_AND_REPORT,
        )
    })? / denominator;
    u64::try_from(rounded).map_err(|_| {
        invalid(
            "the video duration exceeds the supported range",
            KEEP_AND_REPORT,
        )
    })
}
pub(super) fn sha256(path: &Path) -> Result<String, CutError> {
    let mut file = open_read_nofollow(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(source_error)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
pub(super) fn read_nofollow(path: &Path) -> Result<Vec<u8>, CutError> {
    let mut file = open_read_nofollow(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(source_error)?;
    Ok(bytes)
}
fn open_read_nofollow(path: &Path) -> Result<File, CutError> {
    if !is_plain_regular_file(path).map_err(source_error)? {
        return Err(invalid(
            "a recording file is missing or not a regular file",
            RESTORE_VIDEO,
        ));
    }
    open_checked_nofollow(path)
}
/// Verify the opened handle is still a plain file after a concurrent swap,
/// before any bytes are hashed, copied, or decoded.
fn open_checked_nofollow(path: &Path) -> Result<File, CutError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(source_error)?;
    let metadata = file.metadata().map_err(source_error)?;
    if is_open_plain_regular(&metadata) {
        Ok(file)
    } else {
        Err(invalid(
            "a recording file changed while opening",
            KEEP_AND_REPORT,
        ))
    }
}
fn is_open_plain_regular(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_file() && !metadata.file_type().is_symlink() && !is_reparse(metadata)
}
/// Reject name-surrogate reparse points, not placeholders or compressed files.
fn is_reparse(metadata: &std::fs::Metadata) -> bool {
    cut_core::reparse::names_another_entry(metadata)
}
fn source_error(_error: impl std::fmt::Display) -> CutError {
    invalid("A recording file could not be accessed.", CHECK_ACCESS)
}
fn invalid(_detail: impl Into<String>, action: &str) -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        "the paused recording video could not be prepared",
        "The paused recording video could not be prepared.",
    )
    .with_suggested_action(action)
}
#[cfg(all(test, unix))]
#[path = "artifacts_tests.rs"]
mod tests;
