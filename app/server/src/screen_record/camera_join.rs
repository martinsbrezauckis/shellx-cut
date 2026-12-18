//! Join sealed camera runs once, fitting replacement devices to the first picture.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use cut_core::{error_codes, CutError};
use record_core::{CameraArtifact, CameraClockRange, CameraMediaFacts};
use record_recovery::{camera_run_index, MediaFacts, MAX_CAMERA_RUNS};

use super::camera_join_media as media;
use super::capture_artifacts::{resolve_camera_artifact, ValidatedCameraArtifact};
use super::recovery::private_output::{publish, RunDir};

pub(super) const MAX_CAMERA_TAKE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const JOINED_FILE: &str = "camera.joined.mp4";

pub(super) fn refused(cause: &'static str) -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        "The camera recordings could not be joined. Their original files were kept.",
        cause,
    )
        .with_suggested_action("Keep the recording folder and recover the available camera recording, or ask support for help.")
}

pub(super) fn resolve(
    capture_dir: &Path,
    runs: impl IntoIterator<Item = CameraArtifact>,
) -> Result<Option<ValidatedCameraArtifact>, CutError> {
    // Bound even an iterator rather than trusting its size hint.
    let runs: Vec<_> = runs.into_iter().take(MAX_CAMERA_RUNS + 1).collect();
    if runs.len() > MAX_CAMERA_RUNS {
        return Err(refused("A recording can contain at most 16 camera runs."));
    }
    match runs.len() {
        0 => return Ok(None),
        1 => {
            return resolve_camera_artifact(capture_dir, runs.into_iter().next().unwrap()).map(Some)
        }
        _ => {}
    }
    let durations = durations(&runs)?;
    let paths = media::admit_sources(capture_dir, &runs)?;
    super::align_ffmpeg_env();
    let private = RunDir::create(capture_dir)
        .map_err(|_| refused("The camera runs could not be staged for joining."))?;
    let mut total_bytes = 0;
    let mut probes = Vec::new();
    for (index, artifact) in runs.iter().enumerate() {
        let staged = private.file(&format!("run-{index:06}.mp4"));
        if media::stage(&paths[index], &staged, &mut total_bytes)? != artifact.media.sha256 {
            return Err(refused("A camera run changed after it was finalized."));
        }
        let probe = media::probe(&staged)?;
        if probe.width != artifact.media.width
            || probe.height != artifact.media.height
            || probe.frames != artifact.media.frame_count
            || probe.duration_ms != artifact.media.duration_ms
        {
            return Err(refused(
                "A camera run does not match its finalized video facts.",
            ));
        }
        probes.push(probe);
    }
    let facts = join(&private, &probes, &durations)?;
    let rate = facts
        .avg_frame_rate
        .or(facts.r_frame_rate)
        .ok_or_else(|| refused("The joined camera recording has no measured frame rate."))?;
    let fps_num = u32::try_from(rate.num)
        .map_err(|_| refused("The joined camera frame-rate numerator is too large."))?;
    let fps_den = u32::try_from(rate.den)
        .map_err(|_| refused("The joined camera frame-rate denominator is too large."))?;
    let first = &runs[0];
    let last = &runs[runs.len() - 1];
    let staged = private.file(JOINED_FILE);
    let artifact = CameraArtifact::new(
        &first.capture_id,
        "camera_joined",
        JOINED_FILE,
        CameraClockRange {
            first_frame_offset_ms: first.clock.first_frame_offset_ms,
            end_frame_offset_ms: last.clock.end_frame_offset_ms,
        },
        CameraMediaFacts {
            width: first.media.width,
            height: first.media.height,
            fps_num,
            fps_den,
            frame_count: facts.decoded_video_frames,
            duration_ms: facts.duration_ms,
            sha256: media::hash(&staged)?,
        },
        last.terminal_state,
    )
    .map_err(|_| refused("The joined camera information could not be saved."))?;
    let dest = capture_dir.join(JOINED_FILE);
    publish(&staged, &dest)
        .map_err(|_| refused("The joined camera recording could not be saved."))?;
    // Use the ordinary landing hash and containment check for the published result too.
    resolve_camera_artifact(capture_dir, artifact).map(Some)
}

fn durations(runs: &[CameraArtifact]) -> Result<Vec<u64>, CutError> {
    let first = &runs[0];
    let mut family = None;
    let mut durations = Vec::with_capacity(runs.len());
    for (index, run) in runs.iter().enumerate() {
        run.validate()
            .map_err(|_| refused("The camera run information is invalid."))?;
        let leaf = run.video.strip_prefix("camera/").unwrap_or("");
        let (stem, actual_index) = camera_run_index(leaf)
            .ok_or_else(|| refused("A camera run has an unsafe or unrecognized file name."))?;
        if actual_index != index || family.is_some_and(|expected| expected != stem) {
            return Err(refused(
                "A camera run is out of order or belongs to another recording.",
            ));
        }
        family = Some(stem);
        if run.capture_id != first.capture_id || run.clock.end_frame_offset_ms > MAX_CAMERA_TAKE_MS
        {
            return Err(refused(
                "The camera runs have different recording identities or exceed the duration limit.",
            ));
        }
        let next = runs
            .get(index + 1)
            .map(|next| next.clock.first_frame_offset_ms)
            .unwrap_or(run.clock.end_frame_offset_ms);
        if next < run.clock.end_frame_offset_ms {
            return Err(refused("The camera runs overlap on the recording clock."));
        }
        durations.push(next - run.clock.first_frame_offset_ms);
    }
    Ok(durations)
}

/// Recovery has no trustworthy screen anchor. Place the verified runs back-to-back.
pub(super) fn join_recovered(
    capture_dir: &Path,
    paths: &[PathBuf],
    dest: &Path,
) -> Result<(), CutError> {
    if paths.is_empty() || paths.len() > MAX_CAMERA_RUNS {
        return Err(refused("Recovery needs between 1 and 16 camera runs."));
    }
    super::align_ffmpeg_env();
    let private = RunDir::create(capture_dir)
        .map_err(|_| refused("The camera runs could not be staged for joining."))?;
    let mut probes = Vec::with_capacity(paths.len());
    let mut total_bytes = 0;
    for (index, path) in paths.iter().enumerate() {
        let path = super::plain_existing_file_under_dir(
            capture_dir,
            path,
            "camera recovery run",
            "Keep the recording folder and retry recovery.",
        )?;
        let staged = private.file(&format!("run-{index:06}.mp4"));
        media::stage(&path, &staged, &mut total_bytes)?;
        probes.push(media::probe(&staged)?);
    }
    let durations: Vec<_> = probes.iter().map(|probe| probe.duration_ms).collect();
    join(&private, &probes, &durations)?;
    publish(&private.file(JOINED_FILE), dest)
        .map_err(|_| refused("The joined camera recording could not be saved."))
}

fn join(
    private: &RunDir,
    probes: &[media::Probe],
    durations: &[u64],
) -> Result<MediaFacts, CutError> {
    let normalized = probes
        .iter()
        .any(|probe| {
            probe.width != probes[0].width
                || probe.height != probes[0].height
                || probe.nominal_fps != probes[0].nominal_fps
        })
        .then(|| media::normalize_shape(private, probes))
        .transpose()?;
    let probes = normalized.as_deref().unwrap_or(probes);
    if probes
        .iter()
        .any(|probe| probe.signature != probes[0].signature)
    {
        return Err(refused("The camera changed its video settings between recordings. These camera runs cannot be joined without changing their pictures."));
    }
    let duration = durations
        .iter()
        .try_fold(0u64, |sum, value| sum.checked_add(*value))
        .filter(|sum| *sum > 0 && *sum <= MAX_CAMERA_TAKE_MS)
        .ok_or_else(|| refused("The joined camera recording exceeds the duration limit."))?;
    let frames = probes
        .iter()
        .try_fold(0u64, |sum, probe| sum.checked_add(probe.frames))
        .ok_or_else(|| refused("The joined camera frame count is too large."))?;
    media::align_cut_clock(private, probes[0].timebase, durations)?;
    let list = private.file("runs.ffconcat");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&list)
        .map_err(|_| refused("The camera join list could not be saved."))?;
    writeln!(file, "ffconcat version 1.0")
        .map_err(|_| refused("The camera join list could not be saved."))?;
    for (index, duration) in durations.iter().enumerate() {
        writeln!(
            file,
            "file 'run-{index:06}.mp4'\noutpoint {}.{:06}\nduration {}.{:03}",
            probes[index].outpoint_us / 1_000_000,
            probes[index].outpoint_us % 1_000_000,
            duration / 1000,
            duration % 1000
        )
        .map_err(|_| refused("The camera join list could not be saved."))?;
    }
    file.sync_all()
        .map_err(|_| refused("The camera join list could not be saved."))?;
    drop(file);
    let staged = private.file(JOINED_FILE);
    // Concat is allowed only for this generated private list; arbitrary input
    // paths never enter its text. Child files are restricted to local MOV/MP4.
    let mut cmd = Command::new(cut_media::toolpath::ffmpeg());
    cmd.args([
        "-v",
        "error",
        "-nostdin",
        "-n",
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        "concat,mov",
        "-f",
        "concat",
        "-safe",
        "1",
        "-auto_convert",
        "0",
        "-i",
    ])
    .arg(super::strip_verbatim_prefix(&list))
    .args([
        "-map",
        "0:v:0",
        "-c:v",
        "copy",
        "-an",
        "-sn",
        "-dn",
        "-map_metadata",
        "-1",
        "-video_track_timescale",
        "1000000",
    ])
    // A native movie may end part-way through its last encoded frame. The
    // concat duration places the next run but does not cap the final packet.
    // Change only packet duration metadata; encoded pictures stay byte-for-byte.
    .args([
        "-bsf:v",
        &format!(
            "setts=pts=PTS:dts=DTS:duration='min(DURATION,max(1,max(1/(1000000*TB),{duration}/1000/TB-PTS)))'"
        ),
    ])
    .arg(super::strip_verbatim_prefix(&staged));
    media::execute(&mut cmd, "join camera runs")?;
    let facts = record_recovery::verify_media(
        &cut_media::toolpath::ffmpeg().to_string_lossy(),
        &cut_media::toolpath::ffprobe().to_string_lossy(),
        &staged,
    )
    .map_err(|_| refused("The joined camera recording could not be verified."))?;
    if facts.duration_ms != duration
        || facts.decoded_video_frames != frames
        || facts.has_audio
        || facts.width != Some(probes[0].width)
        || facts.height != Some(probes[0].height)
    {
        return Err(refused(
            "The joined camera recording differs from its expected frame count or duration. Its original runs were kept.",
        ));
    }
    Ok(facts)
}
