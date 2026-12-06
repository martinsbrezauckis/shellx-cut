//! `screen_record.recover{capture_id}`: turn an interrupted recording into a
//! clip on the open project's timeline.
//!
//! The recording's own folder is the only input:
//! - video: the normal `source.mp4` of a recording that finished, or the
//!   `recovered.mp4` that recovery stitches from the checkpoints the recorder
//!   closes every 15 seconds (an interrupted capture without a receipt is
//!   sealed here first, exactly like the scan at project open);
//! - sound: `mic.wav` / `system.wav`, or a playable copy of the unfinished
//!   `.mic-wav-*.part` / `.system-wav-*.part` files (see `audio_parts`).
//!
//! Video and sound are joined into `recovered-take.mp4` beside them, imported,
//! and placed after the last clip so nothing already on the timeline moves.
//! When there is sound but no video, the sound is placed on its own track.
//! Nothing in the recording folder is deleted.

use std::path::{Path, PathBuf};

use cut_core::{error_codes, Actor, CutError, VerbResult};
use record_recovery::{
    read_manifest, recover_interrupted, ManifestError, OwnerState, RecordedCameraPresentation,
    RecoveryState,
};
use serde_json::{json, Value};

use super::recovery::private_output::{publish, RunDir};
use super::recovery::{audio_parts, owner::effective_owner, validate_capture_id};
use crate::dispatch::{dispatch, parse_args, snapshot};
use crate::state::AppState;
use cut_core::store::{plain_file_state, PlainFileState};

#[path = "recover_landing.rs"]
mod landing;

pub(crate) const TAKE_FILE: &str = "recovered-take.mp4";
/// Written after a recovered take reached the timeline, so the capture is no
/// longer offered for recovery.
pub(crate) const ADDED_MARKER: &str = "recovered-to-timeline.json";
const RECOVERED_AUDIO_TRACK: &str = "a_recovered";
/// System sound recovered without video goes on its own track, beside the
/// microphone, so both start at the same moment as they were recorded.
const RECOVERED_SYSTEM_TRACK: &str = "a_recovered_system";

struct Media {
    video: Option<PathBuf>,
    mic: Option<PathBuf>,
    system: Option<PathBuf>,
    system_offset_ms: Option<u64>,
    estimated_system_timing: bool,
    /// Inputs left out because they were links or not ordinary files.
    skipped: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MicrophoneMarkerRoute {
    Legacy,
    Switchable,
    Unsafe,
}

fn microphone_marker_route(capture_dir: &Path) -> MicrophoneMarkerRoute {
    let path = capture_dir.join(".capture.json");
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return MicrophoneMarkerRoute::Legacy;
        }
        Err(_) => return MicrophoneMarkerRoute::Unsafe,
        Ok(metadata) if !metadata.file_type().is_file() || metadata.file_type().is_symlink() => {
            return MicrophoneMarkerRoute::Unsafe;
        }
        Ok(_) => {}
    }
    let cut_core::store::BoundedCacheRead::Bytes(bytes) =
        cut_core::store::read_bounded_cache(&path, 1024 * 1024)
    else {
        return MicrophoneMarkerRoute::Unsafe;
    };
    let Ok(Value::Object(marker)) = serde_json::from_slice::<Value>(&bytes) else {
        return MicrophoneMarkerRoute::Unsafe;
    };
    match marker.get("switchable_microphone") {
        Some(Value::Bool(true)) => MicrophoneMarkerRoute::Switchable,
        Some(Value::Bool(false)) | None => MicrophoneMarkerRoute::Legacy,
        _ => MicrophoneMarkerRoute::Unsafe,
    }
}

/// An interrupted camera-only capture has producer-bound screen checkpoints.
/// A baked tail needs either its already published final source or a trusted
/// first-frame pin checked against the decoded recovered camera movie.
struct CameraOnlyRecovery {
    presentation: RecordedCameraPresentation,
    cut_ms: u64,
    baked_source: Option<(PathBuf, u64)>,
    baked_from_timing_pin: bool,
}

impl CameraOnlyRecovery {
    fn notice(&self, camera_file_recovered: bool) -> String {
        if self.baked_source.is_some() {
            return if self.baked_from_timing_pin {
                "The baked camera picture was reconstructed from a verified screen prefix and producer-bound camera timing. Its unsealed camera run may have lost a later tail.".into()
            } else {
                "The producer-published baked camera picture was recovered after the screen cut from its verified final source.".into()
            };
        }
        let camera = if camera_file_recovered {
            "A playable camera file was kept in the recording folder, but its timing against the screen cut is not verified, so it was not placed on the timeline."
        } else {
            "No playable camera tail was recovered after the screen cut."
        };
        let baked = if self.presentation == RecordedCameraPresentation::Baked {
            " The baked camera tail could not be reconstructed without verified camera timing."
        } else {
            ""
        };
        format!(
            "The screen picture was recovered only at or before its recorded camera-only cut at {} ms. {camera}{baked}",
            self.cut_ms
        )
    }
}

fn camera_only_recovery(
    capture_dir: &Path,
    manifest: Option<&record_recovery::CaptureManifest>,
    video: Option<&Path>,
) -> Result<Option<CameraOnlyRecovery>, CutError> {
    let Some(manifest) = manifest else {
        return Ok(None);
    };
    // A complete live receipt may already contain the baked camera tail.
    if !manifest.receipt.as_ref().is_some_and(|receipt| {
        matches!(
            receipt.state,
            RecoveryState::Recovered | RecoveryState::Quarantined
        ) && receipt.source.as_deref() == Some("recovered.mp4")
    }) {
        return Ok(None);
    }
    let Some(cut) = manifest
        .settings_cuts()
        .iter()
        .find(|cut| cut.screen_end.is_some())
    else {
        return Ok(None);
    };
    let presentation = cut.camera_presentation.ok_or_else(|| {
        refusal(
            error_codes::CONFLICT,
            "the recovered camera-only cut has no presentation choice",
            "the pause journal ends the screen without its admitted camera presentation".into(),
            "keep the recording folder and contact support for recovery",
        )
    })?;
    let video = video.ok_or_else(|| {
        refusal(
            error_codes::CONFLICT,
            "the recovered camera-only take has no verified screen prefix",
            "the pause journal records a screen end, but no screen checkpoint video was recovered"
                .into(),
            "keep the recording folder and contact support for recovery",
        )
    })?;
    // collect() already admitted this source against its producer record. A
    // complete decode here establishes that no screen picture crosses the cut.
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    let facts =
        record_recovery::verify_media(&ffmpeg.to_string_lossy(), &ffprobe.to_string_lossy(), video)
            .map_err(|_| {
                refusal(
                    error_codes::IO,
                    "the recovered screen prefix could not be verified",
                    "The video tool could not verify the saved screen picture.".into(),
                    "keep the recording folder and contact support for recovery",
                )
            })?;
    if facts.duration_ms > cut.recorded_ms.saturating_add(100) {
        return Err(refusal(
            error_codes::CONFLICT,
            "the recovered screen picture crosses its camera-only cut",
            "The screen picture extends beyond the recorded end of the screen cut.".into(),
            "keep the recording folder and contact support for recovery",
        ));
    }
    let baked_source = if presentation == RecordedCameraPresentation::Baked {
        let final_source = capture_dir.join("source.mp4");
        match plain_file_state(&final_source) {
            PlainFileState::Missing => None,
            PlainFileState::NotPlain => {
                return Err(refusal(
                    error_codes::CONFLICT,
                    "the baked camera source is not an ordinary file",
                    "The baked camera picture is stored in a link or an unusual file.".into(),
                    "keep the recording folder and contact support for recovery",
                ));
            }
            PlainFileState::Plain => {
                if !record_recovery::source_origin_matches(capture_dir, manifest, &final_source)
                    .map_err(|_| {
                        refusal(
                            error_codes::CONFLICT,
                            "the baked camera source origin could not be checked",
                            "The producer record for the baked camera picture could not be read."
                                .into(),
                            "keep the recording folder and contact support for recovery",
                        )
                    })?
                {
                    return Err(refusal(
                        error_codes::CONFLICT,
                        "the baked camera source does not match its producer record",
                        "source.mp4 has no matching checkpoint and pause origin".into(),
                        "keep the recording folder and contact support for recovery",
                    ));
                }
                let full = record_recovery::verify_media(
                    &ffmpeg.to_string_lossy(),
                    &ffprobe.to_string_lossy(),
                    &final_source,
                )
                .map_err(|_| {
                    refusal(
                        error_codes::IO,
                        "the baked camera source could not be verified",
                        "The video tool could not verify the baked camera picture.".into(),
                        "keep the recording folder and contact support for recovery",
                    )
                })?;
                let canvas = manifest
                    .checkpoints
                    .first()
                    .and_then(|checkpoint| checkpoint.media.as_ref())
                    .and_then(|media| media.width.zip(media.height));
                if canvas != full.width.zip(full.height) || full.duration_ms <= cut.recorded_ms {
                    return Err(refusal(
                        error_codes::CONFLICT,
                        "the baked camera source does not cover the recorded tail",
                        "The baked camera picture has a different size or ends before the camera-only part.".into(),
                        "keep the recording folder and contact support for recovery",
                    ));
                }
                Some((final_source, full.duration_ms))
            }
        }
    } else {
        None
    };
    Ok(Some(CameraOnlyRecovery {
        presentation,
        cut_ms: cut.recorded_ms,
        baked_source,
        baked_from_timing_pin: false,
    }))
}

fn refusal(code: &str, message: &str, cause: String, action: &str) -> CutError {
    CutError::new(code, message, cause).with_suggested_action(action)
}

fn recovery_refusal(error: ManifestError) -> CutError {
    match error {
        ManifestError::StitchLimit(reason) => refusal(
            error_codes::IO,
            "this recording cannot be joined within the safety limit",
            reason.into(),
            "keep the original capture folder and contact support for recovery",
        ),
        _ => refusal(
            error_codes::IO,
            "the saved parts of this recording could not be joined",
            "The saved parts of this recording could not be joined.".into(),
            "the files stay in files_folder; try again, or dismiss the notice",
        ),
    }
}

/// The fixed sentence for a damaged or changed journal of `capture_dir`, when
/// one of its checks failed. Never the journal's own text.
fn journal_notice(capture_dir: &Path) -> Option<String> {
    record_recovery::journal_problem(capture_dir).map(|problem| problem.notice)
}

/// A refusal that also says why, when the reason is a journal that failed a check.
fn with_journal_notice(mut error: CutError, capture_dir: &Path) -> CutError {
    if let Some(sentence) = journal_notice(capture_dir) {
        error.cause = format!("{} {sentence}", error.cause);
    }
    error
}

/// Seal the capture when no receipt exists yet and its owner is gone.
fn ensure_sealed(capture_dir: &Path, capture_id: &str) -> Result<(), CutError> {
    let manifest = read_manifest(capture_dir).map_err(|_| {
        with_journal_notice(
            refusal(
                error_codes::IO,
                "this recording's journal cannot be read",
                "This recording's journal cannot be read.".into(),
                "the files stay in files_folder; recover them by hand or dismiss the notice",
            ),
            capture_dir,
        )
    })?;
    if manifest.receipt.is_some() {
        return Ok(());
    }
    match effective_owner(&manifest.start, capture_id) {
        OwnerState::Dead => {}
        OwnerState::Alive | OwnerState::Ambiguous => {
            return Err(refusal(
                error_codes::CONFLICT,
                "another running ShellX Cut still owns this recording",
                format!(
                    "process {} that recorded it is still running or cannot be checked",
                    manifest.start.owner_pid
                ),
                "close the other ShellX Cut window, then recover again",
            ))
        }
    }
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    recover_interrupted(
        capture_dir,
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
        OwnerState::Dead,
    )
    .map_err(|error| with_journal_notice(recovery_refusal(error), capture_dir))?;
    Ok(())
}

/// A finished sound file, or a playable copy of the unfinished one. Every
/// input must be an ordinary single-name file: a planted link is skipped (and
/// reported), never read into the project.
fn sound(
    capture_dir: &Path,
    finished: &str,
    prefix: &str,
    copy: &str,
    skipped: &mut Vec<String>,
) -> Option<PathBuf> {
    let finished_path = capture_dir.join(finished);
    match plain_file_state(&finished_path) {
        PlainFileState::Plain => return Some(finished_path),
        PlainFileState::NotPlain => {
            skipped.push(format!(
                "{finished} is a link or not an ordinary file; it was not used"
            ));
            return None;
        }
        PlainFileState::Missing => {}
    }
    let part = audio_parts::find_part(capture_dir, prefix)?;
    let copy = capture_dir.join(copy);
    match audio_parts::repair_wav_copy(&part, &copy) {
        Ok(audio_parts::Repair::Saved(_frames)) => Some(copy),
        Ok(audio_parts::Repair::Empty) => None,
        Ok(audio_parts::Repair::Refused(_)) => {
            skipped.push("Unfinished sound could not be used. The file was left untouched.".into());
            None
        }
        Err(_) => {
            skipped.push("Unfinished sound could not be copied.".into());
            None
        }
    }
}

/// The finished video a capture's receipt names, as `screen_record.recover`
/// admits it. The one rule: the receipt's state must be Complete, Recovered or
/// Quarantined and its file must be an ordinary file inside the recording
/// folder. `screen_record.pending` and `screen_record.recovery_status` call
/// this same function, so what they offer is what recover adds.
pub(crate) enum FinishedVideo {
    /// The journal cannot be read: recover refuses in `ensure_sealed`, before
    /// it looks at any file of the folder.
    Unreadable,
    /// No receipt: the verified parts are stitched.
    NoReceipt,
    /// A receipt exists but names no finished file recover would add.
    NoFile,
    /// An ordinary file; the receipt's state is kept for the damaged-log wording.
    Plain(PathBuf, RecoveryState),
    /// The named file is a link or not an ordinary file: recover refuses.
    NotPlain,
}

impl FinishedVideo {
    /// Recover stops on these two before it reaches sound or camera files
    /// (`ensure_sealed` and `collect`), so an inventory must not offer the
    /// folder however much sound or camera it holds.
    pub(crate) fn recover_refuses(&self) -> bool {
        matches!(self, Self::Unreadable | Self::NotPlain)
    }
}

/// Parts verified, but the receipt leaves no finished file for recover to add
/// (`NoFile`): the one fact the pending row and the recover error both say, so
/// neither claims that "no part could be checked". `NoFile` covers three
/// reasons (a receipt state with no result, no named source, a named source
/// that is absent), so callers must say only "there is no finished video file
/// to add", never that a file is missing. Recover's refusal and the row's
/// `can_recover` are unchanged; this only says what was checked.
pub(crate) fn verified_parts_without_video(capture_dir: &Path) -> bool {
    matches!(finished_video(capture_dir), FinishedVideo::NoFile)
        && record_recovery::journal_problem(capture_dir)
            .is_some_and(|problem| problem.parts_kept > 0)
}

pub(crate) fn finished_video(capture_dir: &Path) -> FinishedVideo {
    let Ok(manifest) = read_manifest(capture_dir) else {
        return FinishedVideo::Unreadable;
    };
    let Some(receipt) = manifest.receipt else {
        return FinishedVideo::NoReceipt;
    };
    if !matches!(
        receipt.state,
        RecoveryState::Complete | RecoveryState::Recovered | RecoveryState::Quarantined
    ) {
        return FinishedVideo::NoFile;
    }
    let Some(name) = receipt.source.as_deref() else {
        return FinishedVideo::NoFile;
    };
    let path = capture_dir.join(name);
    match plain_file_state(&path) {
        PlainFileState::Plain => FinishedVideo::Plain(path, receipt.state),
        PlainFileState::Missing => FinishedVideo::NoFile,
        PlainFileState::NotPlain => FinishedVideo::NotPlain,
    }
}

fn collect(
    capture_dir: &Path,
    capture_id: &str,
    paused: Option<&record_recovery::CaptureManifest>,
) -> Result<Media, CutError> {
    let video = match finished_video(capture_dir) {
        FinishedVideo::Plain(path, _) => Some(path),
        FinishedVideo::Unreadable | FinishedVideo::NoReceipt | FinishedVideo::NoFile => None,
        FinishedVideo::NotPlain => {
            return Err(refusal(
                error_codes::CONFLICT,
                "recovery refused: the saved video in this recording folder is a link or not an ordinary file",
                "The saved video was left untouched and nothing outside the project was read.".into(),
                "delete that file from the recording folder, then recover again",
            ))
        }
    };
    if let (Some(manifest), Some(video)) = (paused, video.as_deref()) {
        super::paused_take_guard::admit_recovered_source(capture_dir, manifest, video)?;
    }
    let mut skipped = Vec::new();
    let mic_manifest = capture_dir.join("mic-sources.json");
    let use_mic_manifest = !matches!(
        std::fs::symlink_metadata(&mic_manifest),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    );
    let mic = if use_mic_manifest {
        let manifest = read_manifest(capture_dir)
            .map_err(|error| with_journal_notice(recovery_refusal(error), capture_dir))?;
        super::switchable_microphone::recover_verified_runs(capture_dir, capture_id, &manifest)
            .map_err(|error| {
                refusal(
                    &error.code,
                    "The microphone recording could not be recovered.",
                    "The saved microphone parts could not be verified and joined.".into(),
                    "Keep the recording folder and contact support for recovery.",
                )
            })?
    } else {
        match microphone_marker_route(capture_dir) {
            MicrophoneMarkerRoute::Legacy => sound(
                capture_dir,
                "mic.wav",
                "mic-wav",
                "mic.recovered.wav",
                &mut skipped,
            ),
            MicrophoneMarkerRoute::Switchable => {
                skipped.push("the switchable microphone's first run ledger was not saved; no unverified legacy sound was imported".into());
                None
            }
            MicrophoneMarkerRoute::Unsafe => {
                skipped.push("the recording marker is unsafe or unreadable; microphone sound was not imported".into());
                None
            }
        }
    };
    if let Some(manifest) = paused {
        if let Some(interrupted) =
            super::paused_audio::InterruptedSound::admit(capture_dir, manifest)?
        {
            let estimated_system_timing = interrupted.estimated;
            let (mic, system, offset) =
                interrupted.save(capture_dir, manifest.pause_spans(), mic)?;
            return Ok(Media {
                video,
                mic,
                system: Some(system),
                system_offset_ms: Some(offset),
                estimated_system_timing,
                skipped,
            });
        }
    }
    let system = sound(
        capture_dir,
        "system.wav",
        "system-wav",
        "system.recovered.wav",
        &mut skipped,
    );
    let system_offset_ms = super::system_audio::read_timing(capture_dir)
        .ok()
        .flatten()
        .and_then(|timing| timing.first_packet_offset_ms);
    let (mic, system, system_offset_ms) = if let Some(manifest) = paused {
        let pauses = manifest.pause_spans();
        let (mic, system, _) =
            super::paused_audio::materialize(capture_dir, pauses, mic, system, None)?;
        (
            mic,
            system,
            super::paused_audio::optional_compact_offset(Some(pauses), system_offset_ms),
        )
    } else {
        (mic, system, system_offset_ms)
    };
    Ok(Media {
        video,
        mic,
        system,
        system_offset_ms,
        estimated_system_timing: false,
        skipped,
    })
}

async fn import_and_wait(state: &AppState, actor: &Actor, path: &Path) -> Result<String, CutError> {
    let imported = crate::dispatch::media_import(
        state,
        json!({"path": path.display().to_string(), "rationale": "auto: screen_record.recover", "auto_place": false}),
        actor.clone(),
    )
    .await
    .map_err(recovered_import_error)?;
    if let Some(error) = imported.error.clone() {
        return Err(recovered_import_error(error));
    }
    let result = imported.result.unwrap_or(Value::Null);
    let asset_id = result["asset_id"].as_str().unwrap_or_default().to_string();
    if let Some(job) = result["job_id"].as_str() {
        for _ in 0..200 {
            let status = Box::pin(dispatch(
                state,
                "jobs.status",
                json!({"job_id": job}),
                actor.clone(),
            ))
            .await;
            let job_state = status
                .result
                .as_ref()
                .and_then(|value| value["state"].as_str())
                .unwrap_or("");
            if job_state == "failed" {
                return Err(status
                    .result
                    .as_ref()
                    .and_then(|value| value.get("error"))
                    .and_then(|error| serde_json::from_value::<CutError>(error.clone()).ok())
                    .map(recovered_import_error)
                    .unwrap_or_else(|| {
                        CutError::new(
                            error_codes::JOB_FAILED,
                            "the recovered recording could not be imported",
                            "the import job failed without a reason",
                        )
                        .with_suggested_action(
                            "Check that the recording files are readable, then recover again.",
                        )
                    }));
            }
            if job_state == "done" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
    }
    Ok(asset_id)
}

fn recovered_import_error(mut error: CutError) -> CutError {
    let (message, cause, action) = match (error.code.as_str(), error.cause.as_str()) {
        (error_codes::NO_PROJECT | error_codes::CONFLICT, _) => return error,
        (error_codes::NOT_FOUND, _) => (
            "The recovered recording file could not be found.",
            "The recording file must exist and be readable.",
            "Keep the recording folder and restore its missing file, then recover again.",
        ),
        (_, "path points to a folder rather than one media file") => (
            "The recovered recording needs a media file.",
            "The recording file is a folder.",
            "Restore the recording file, then recover again.",
        ),
        (error_codes::UNREADABLE_MEDIA, cause) if cause.ends_with(": file size is 0 bytes") => (
            "The recovered recording file is empty.",
            "The recording file has no media bytes.",
            "Check that the file finished copying or downloading, then import it again.",
        ),
        _ => (
            "The recovered recording could not be imported.",
            "The recording file could not be read as media.",
            "Check access to the recording files, then recover again.",
        ),
    };
    error.message = message.into();
    error.cause = cause.into();
    error.suggested_action = Some(action.into());
    error
}

/// The probed length of an imported asset.
async fn asset_duration_ms(state: &AppState, asset_id: &str) -> Option<u64> {
    let guard = state.project.read().await;
    guard
        .as_ref()?
        .project
        .assets
        .get(asset_id)?
        .probe
        .as_ref()?
        .get("duration_ms")?
        .as_u64()
}

/// The sound recorded after the saved picture of an interrupted take: the
/// joined take ends with its picture, so this sound would be lost. Each file
/// gives `(file, track, timeline offset, source range)` to place right after
/// the picture, from the same files, at the moment it was recorded.
fn sound_tails(media: &Media, picture_ms: u64) -> Vec<(PathBuf, &'static str, u64, [u64; 2])> {
    // System sound starts this long after the picture's first frame.
    let system_offset = media.system_offset_ms.unwrap_or(0);
    [
        (media.mic.as_ref(), 0, RECOVERED_AUDIO_TRACK),
        (media.system.as_ref(), system_offset, RECOVERED_SYSTEM_TRACK),
    ]
    .into_iter()
    .filter_map(|(path, starts_at, track)| {
        let path = path?;
        let length = super::recovered_extent::sound_ms(path)?;
        let from = picture_ms.saturating_sub(starts_at);
        (length >= from.saturating_add(super::recovered_extent::SOUND_SPOOL_SLACK_MS)).then(|| {
            (
                path.clone(),
                track,
                picture_ms.max(starts_at),
                [from, length],
            )
        })
    })
    .collect()
}

/// Record that this capture's take was added (best effort; a failure only
/// means the capture may be offered again).
fn mark_added(capture_dir: &Path) {
    let Ok(run) = RunDir::create(capture_dir) else {
        return;
    };
    let staged = run.file(ADDED_MARKER);
    let body = serde_json::json!({
        "added_unix_ms": super::active_capture::unix_ms_now(),
        "camera_checked": true,
    });
    if std::fs::write(&staged, body.to_string()).is_ok() {
        let _ = publish(&staged, &capture_dir.join(ADDED_MARKER));
    }
}

pub(crate) async fn recover_handler(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        capture_id: String,
    }
    let args: Args = parse_args(args)?;
    validate_capture_id(&args.capture_id)?;
    {
        let project = state.project.read().await;
        crate::request_control::origin::ensure_current_origin(project.as_ref())?;
    }
    let (_project, _edl, dir, _at) = snapshot(state).await?;
    let capture = super::existing_capture_dir(&dir, &args.capture_id);
    if let Ok(Some(folder)) = &capture {
        super::paused_take_guard::recoverable_pause_manifest(folder)?;
    }
    super::recovery::background::refuse_while_preparing(&dir)?;
    if super::capture_registry::is_capture_active(&args.capture_id) {
        return Err(refusal(
            error_codes::CONFLICT,
            "this recording is still running",
            "a running recording is saved by Stop, not recovered".into(),
            "stop it with screen_record.stop",
        ));
    }
    let Some(capture_dir) = capture? else {
        return Err(refusal(
            error_codes::NOT_FOUND,
            "this recording is not in the open project",
            "There is no recording folder for this take in the open project.".into(),
            "open the recording's project (project_path in screen_record.pending) with project.open, then recover again",
        ));
    };
    let capture_dir = super::strip_verbatim_prefix(&capture_dir);
    super::paused_take_guard::recoverable_pause_manifest(&capture_dir)?;
    if super::recover_camera::kept_after_legacy_recovery(&capture_dir, None) {
        return Err(refusal(
            error_codes::CONFLICT,
            "This take was already added to the timeline.",
            "Its camera files are still in the recording folder.".into(),
            "Look in the Camera folder for this take in the project's recording cache.",
        ));
    }
    let folder = capture_dir.display().to_string();
    ensure_sealed(&capture_dir, &args.capture_id)?;
    let paused = super::paused_take_guard::recoverable_pause_manifest(&capture_dir)?;
    let mut media = collect(&capture_dir, &args.capture_id, paused.as_ref())?;
    let mut camera_only =
        camera_only_recovery(&capture_dir, paused.as_ref(), media.video.as_deref())?;
    if let Some((source, _)) = camera_only
        .as_ref()
        .and_then(|cut| cut.baked_source.as_ref())
    {
        media.video = Some(source.clone());
    }
    let camera_report = if camera_only
        .as_ref()
        .is_some_and(|cut| cut.baked_source.is_some())
    {
        // The producer already verified and baked the camera into its one
        // source. Do not recover a second camera clip from the raw sidecar.
        super::recover_camera::CameraRecoveryReport::default()
    } else {
        super::recover_camera::prepare_for_recover(&capture_dir)?
    };
    if let (Some(cut), Some(manifest), Some(screen_prefix)) = (
        camera_only.as_mut(),
        paused.as_ref(),
        media.video.as_deref(),
    ) {
        if cut.presentation == RecordedCameraPresentation::Baked && cut.baked_source.is_none() {
            if let Some(baked) = super::recover_camera_timing::try_bake(
                &capture_dir,
                manifest,
                screen_prefix,
                cut.cut_ms,
                &camera_report,
            )? {
                media.video = Some(baked.0.clone());
                cut.baked_source = Some(baked);
                cut.baked_from_timing_pin = true;
            }
        }
    }
    let take: PathBuf;
    let mut sound_only: Vec<(PathBuf, &str)> = Vec::new();
    match &media.video {
        Some(video) => {
            if media.mic.is_none() && media.system.is_none() {
                take = video.clone();
            } else {
                let joined = capture_dir.join(TAKE_FILE);
                let offset = media.system_offset_ms;
                // ffmpeg writes only inside a private folder this run created;
                // the result is then renamed to its name in the recording folder.
                let run = RunDir::create(&capture_dir).map_err(|_| {
                    refusal(
                        error_codes::IO,
                        "the recording folder cannot be written",
                        "The recording folder could not be written.".into(),
                        "check that the project folder is writable, then recover again",
                    )
                })?;
                let staged = run.file(TAKE_FILE);
                let (video, mic, system) = (video.clone(), media.mic.clone(), media.system.clone());
                let out = staged.clone();
                tokio::task::spawn_blocking(move || {
                    super::mux_raw_sources(&video, mic.as_deref(), system.as_deref(), offset, &out)
                })
                .await
                .map_err(|_| {
                    CutError::new(
                        error_codes::IO,
                        "recording recovery stopped",
                        "Recording recovery stopped before it could finish.",
                    )
                    .with_suggested_action("Keep the recording files and try recovery again; if it still fails, report this message to support.")
                })?
                .map_err(|error| super::raw_mux::recovery_mux_error(&args.capture_id, error))?;
                publish(&staged, &joined).map_err(|refused| {
                    let cause = if refused.0.ends_with("it was left untouched") {
                        "The existing recovered take was left untouched."
                    } else {
                        "The recovered recording could not be saved."
                    };
                    refusal(
                        error_codes::CONFLICT,
                        "recovery refused: the recovered take could not be saved by its name",
                        cause.into(),
                        "delete recovered-take.mp4 from the recording folder, then recover again",
                    )
                })?;
                take = joined;
            }
        }
        None => {
            sound_only.extend(
                media
                    .mic
                    .iter()
                    .map(|path| (path.clone(), RECOVERED_AUDIO_TRACK)),
            );
            sound_only.extend(
                media
                    .system
                    .iter()
                    .map(|path| (path.clone(), RECOVERED_SYSTEM_TRACK)),
            );
            if let Some((first, _)) = sound_only.first().cloned() {
                take = first;
            } else if let Some((_, cam_path)) = camera_report.recovered_takes.first() {
                take = cam_path.clone();
            } else {
                let mut cause = if verified_parts_without_video(&capture_dir) {
                    "its parts were checked and kept, but there is no finished video file to add and no sound was kept".to_string()
                } else if record_recovery::journal_problem(&capture_dir).is_some() {
                    // Parts may exist; none of them passed its check.
                    "no part of the video could be checked and no sound was kept".to_string()
                } else {
                    "it stopped before the first part of the video was saved (parts are saved every 15 seconds) and no sound was kept".to_string()
                };
                if !camera_report.unreadable.is_empty() {
                    cause.push_str(". ");
                    cause.push_str(super::recover_camera::unreadable_camera_detail(
                        &camera_report.unreadable,
                    ));
                }
                return Err(with_journal_notice(
                    refusal(
                        error_codes::NOTHING_RECOVERABLE,
                        "nothing can be recovered from this recording",
                        cause,
                        "dismiss the notice with screen_record.pending_dismiss; the leftover files stay in files_folder",
                    ),
                    &capture_dir,
                ));
            }
        }
    }

    let mut placements = Vec::new();
    let mut sound_placed = false;
    let all_markers = if paused.is_some() && media.video.is_some() {
        super::clip_markers::read_verified_recovered_markers(&capture_dir)
    } else {
        super::clip_markers::read_capture_markers(&capture_dir)
    };
    let mut attached_markers = 0usize;
    let mut remaining_markers = all_markers;
    // Markers whose sidecar could not be written: the person is told, never silent.
    let mut sidecar_notice: Option<String> = None;
    if media.video.is_some() {
        let take_dur = cut_media::probe(&take).ok().and_then(|p| p.duration_ms);
        let (video_markers, after_video): (Vec<_>, Vec<_>) = remaining_markers
            .into_iter()
            .partition(|m| take_dur.is_some_and(|d| m.source_ms < d));
        attached_markers += video_markers.len();
        if let Err(error) =
            super::clip_markers::write_file_sidecar(&take, video_markers.clone(), None)
        {
            sidecar_notice = sidecar_notice.or(super::clip_markers::sidecar_failure_notice(
                video_markers.len(),
                "the recovered recording",
                &error,
            ));
        }
        let asset = import_and_wait(state, &actor, &take).await?;
        placements.push(landing::Placement::new(
            asset.clone(),
            "v1",
            "video",
            0,
            None,
            video_markers,
        ));
        remaining_markers = after_video;
        if let Some(picture) = asset_duration_ms(state, &asset).await {
            let system_offset = media.system_offset_ms.unwrap_or(0);
            let tails = sound_tails(&media, picture);
            for (path, track, at, range) in tails {
                let starts_at = if track == RECOVERED_SYSTEM_TRACK {
                    system_offset
                } else {
                    0
                };
                let mut for_tail = Vec::new();
                let mut next_remaining = Vec::new();
                for mut m in remaining_markers {
                    if let Some(rel) = m.source_ms.checked_sub(starts_at) {
                        if rel >= range[0] && rel < range[1] {
                            m.source_ms = rel;
                            for_tail.push(m);
                            continue;
                        }
                    }
                    next_remaining.push(m);
                }
                remaining_markers = next_remaining;
                attached_markers += for_tail.len();
                let sound = import_and_wait(state, &actor, &path).await?;
                placements.push(landing::Placement::new(
                    sound,
                    track,
                    "audio",
                    at,
                    Some(range),
                    for_tail,
                ));
                sound_placed = true;
            }
        }
    } else {
        let system_offset = media.system_offset_ms.unwrap_or(0);
        for (path, track) in &sound_only {
            let starts_at = if *track == RECOVERED_SYSTEM_TRACK {
                system_offset
            } else {
                0
            };
            let audio_dur = cut_media::probe(path).ok().and_then(|p| p.duration_ms);
            let mut for_audio = Vec::new();
            let mut next_remaining = Vec::new();
            for mut m in remaining_markers {
                if let Some(rel) = m.source_ms.checked_sub(starts_at) {
                    if audio_dur.is_some_and(|d| rel < d) {
                        m.source_ms = rel;
                        for_audio.push(m);
                        continue;
                    }
                }
                next_remaining.push(m);
            }
            remaining_markers = next_remaining;
            attached_markers += for_audio.len();
            if let Err(error) =
                super::clip_markers::write_file_sidecar(path, for_audio.clone(), None)
            {
                sidecar_notice = sidecar_notice.or(super::clip_markers::sidecar_failure_notice(
                    for_audio.len(),
                    "the recovered recording",
                    &error,
                ));
            }
            let asset = import_and_wait(state, &actor, path).await?;
            placements.push(landing::Placement::new(
                asset, track, "audio", 0, None, for_audio,
            ));
        }
    }
    if camera_only.is_none() {
        for (_name, cam_path) in &camera_report.recovered_takes {
            let cam_asset = import_and_wait(state, &actor, cam_path).await?;
            placements.push(landing::Placement::new(
                cam_asset,
                super::recover_camera::RECOVERED_CAMERA_TRACK,
                "video",
                0,
                None,
                Vec::new(),
            ));
        }
    }
    let (clips, format, format_warning) = landing::commit(state, &actor, &dir, placements).await?;
    super::pending_recordings::remove(&args.capture_id);
    mark_added(&capture_dir);
    let video_recovered = media.video.is_some();
    let camera_file_recovered = !camera_report.recovered_takes.is_empty();
    let camera_recovered = (camera_only.is_none() && camera_file_recovered)
        || camera_only
            .as_ref()
            .is_some_and(|cut| cut.baked_source.is_some());
    // What was kept against how long it was recorded, in the same words on
    // every system (see recovered_extent).
    let mut extent = super::recovered_extent::measure(
        &capture_dir,
        video_recovered,
        &[media.mic.as_deref(), media.system.as_deref()],
    );
    if let Some((cut, (_, full_ms))) = camera_only
        .as_ref()
        .and_then(|cut| cut.baked_source.as_ref().map(|source| (cut, source)))
    {
        extent.recovered_ms = *full_ms;
        extent.recorded_ms_at_least = extent.recorded_ms_at_least.max(*full_ms);
        extent.lost_tail_lower_bound_ms = extent.recorded_ms_at_least.saturating_sub(*full_ms);
        if !cut.baked_from_timing_pin {
            extent.longer_unknown = false;
            extent.sound_of_lost_kept = false;
        }
    }
    // A journal that failed a check is read once, for the extent words and for
    // the notice at the end of the reply.
    let journal_problem = record_recovery::journal_problem(&capture_dir);
    // A finished recording (its receipt says Complete) whose log failed a check
    // is added as the file it is: the reported length is that file's own, not
    // what the checked parts add up to.
    let finished_as_saved = journal_problem.is_some()
        && camera_only.is_none()
        && video_recovered
        && read_manifest(&capture_dir)
            .ok()
            .and_then(|manifest| manifest.receipt)
            .is_some_and(|receipt| receipt.state == RecoveryState::Complete);
    if finished_as_saved {
        // The file actually imported: with joined sound that is the joined
        // take, not the finished video it was made from. When the probe gives
        // no length the journal-derived figure above stays.
        if let Some(length) = cut_media::probe(&take)
            .ok()
            .and_then(|probe| probe.duration_ms)
        {
            extent.recovered_ms = length;
            extent.recorded_ms_at_least = extent.recorded_ms_at_least.max(length);
            extent.lost_tail_lower_bound_ms = 0;
            extent.longer_unknown = false;
            extent.sound_of_lost_kept = false;
        }
    }
    let parts_dropped = journal_problem
        .as_ref()
        .is_some_and(|problem| problem.parts_dropped > 0);
    let extent_sentence = if finished_as_saved {
        format!(
            "The finished recording ({}) was added as it was saved.",
            super::recovered_extent::duration_words(extent.recovered_ms)
        )
    } else if parts_dropped {
        // The dropped parts WERE saved; they failed their check. Never "not
        // saved": the notice below says what Cut could check.
        extent.checked_sentence_after_placing(sound_placed)
    } else if camera_only
        .as_ref()
        .is_some_and(|cut| cut.baked_from_timing_pin)
        && extent.lost_tail_lower_bound_ms == 0
        && !extent.longer_unknown
    {
        format!(
            "Recovered {} of the available camera picture.",
            super::recovered_extent::duration_words(extent.recovered_ms)
        )
    } else {
        extent.sentence_after_placing(sound_placed)
    };
    let mut message = if video_recovered {
        format!("{extent_sentence} The recovered recording was added to the end of the timeline.")
    } else if !sound_only.is_empty() {
        // Sound only: "all that was recorded" would read as if nothing was
        // lost, while none of the picture was saved.
        format!(
            "Only the sound of this recording could be recovered ({} of sound): {}. It was added to the end of the timeline.",
            super::recovered_extent::duration_words(extent.recovered_ms),
            if journal_problem.is_some() {
                // The picture parts exist but did not pass their check.
                "none of the picture parts could be checked".to_string()
            } else {
                format!(
                    "none of its picture was saved, because the recording stopped before the first part of the picture was closed (every {})",
                    super::recovered_extent::duration_words(super::recovery::CHECKPOINT_INTERVAL_MS)
                )
            },
        )
    } else {
        "The camera (not finalized) recording was added to the end of the timeline.".to_string()
    }
    .replace("  ", " ")
    .trim()
    .to_string();
    let camera_notice = if camera_only.is_some() {
        super::recover_camera::unreadable_camera_detail(&camera_report.unreadable).to_owned()
    } else {
        super::recover_camera::recover_camera_notice(&camera_report)
    };
    if !camera_notice.is_empty() {
        message.push(' ');
        message.push_str(&camera_notice);
    }
    if let Some(camera_only) = camera_only.as_ref() {
        message.push(' ');
        message.push_str(&camera_only.notice(camera_file_recovered));
    }
    if let Some(warning) = format_warning {
        message.push(' ');
        message.push_str(&warning);
    }
    if media.estimated_system_timing {
        message.push_str(" Cut estimated when to place the saved system sound.");
    }
    if system_sound_requested(&capture_dir) && media.system.is_none() {
        // Row 185: say it instead of letting a silent track look complete.
        message.push_str(
            " System sound was recorded but could not be recovered: none of it had been saved to disk when the recording was interrupted.",
        );
    }
    let clip_markers_notice = [
        super::clip_markers::recover_unplaced_notice(&remaining_markers),
        sidecar_notice,
    ]
    .into_iter()
    .flatten()
    .reduce(|first, second| format!("{first} {second}"));
    if let Some(ref notice) = clip_markers_notice {
        message.push(' ');
        message.push_str(notice);
    }
    // A journal that failed a check is said in the reply, with what was kept.
    if let Some(problem) = journal_problem.as_ref() {
        message.push(' ');
        message.push_str(&problem.notice);
    }
    Ok(VerbResult::ok(json!({
        "capture_id": args.capture_id,
        "format": format,
        "clip_ids": clips,
        "take_path": take.display().to_string(),
        "video_recovered": video_recovered,
        "camera_recovered": camera_recovered,
        "camera_file_recovered": camera_file_recovered,
        "camera_only_cut_recovered": camera_only.is_some(),
        "camera_timing_verified": camera_only.as_ref().map(|cut| cut.baked_source.is_some()),
        "presentation_recovered_as": camera_only.as_ref().map(|cut| if cut.baked_source.is_some() { "baked" } else { "screen_prefix_only" }),
        "camera_files": camera_report.files,
        "microphone_recovered": media.mic.is_some(),
        "system_audio_recovered": media.system.is_some(),
        "recovered_ms": extent.recovered_ms,
        "recorded_ms_at_least": extent.recorded_ms_at_least,
        "lost_tail_lower_bound_ms": extent.lost_tail_lower_bound_ms,
        "recorded_longer_unknown": extent.longer_unknown,
        "sound_after_picture": sound_placed,
        "settings_cuts": paused.as_ref().map(record_recovery::CaptureManifest::settings_cuts),
        "files_folder": folder,
        "skipped_files": media.skipped,
        "message": message,
        "journal_problem": journal_problem,
        "clip_markers_added": attached_markers,
        "clip_markers_notice": clip_markers_notice,
    })))
}

/// System sound was explicitly requested at Start or at a confirmed cut.
fn system_sound_requested(capture_dir: &Path) -> bool {
    if record_recovery::read_manifest(capture_dir).is_ok_and(|manifest| {
        manifest
            .settings_cuts()
            .iter()
            .any(|cut| cut.system_audio_enabled == Some(true))
    }) {
        return true;
    }
    let marker = capture_dir.join(".capture.json");
    if !record_recovery::is_plain_regular_file(&marker).unwrap_or(false) {
        return false;
    }
    match cut_core::store::read_bounded_cache(&marker, 1024 * 1024) {
        cut_core::store::BoundedCacheRead::Bytes(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|marker| marker.get("system_audio").and_then(Value::as_bool))
            .unwrap_or(false),
        _ => false,
    }
}

#[cfg(test)]
#[path = "recover_take_tests.rs"]
mod tests;
