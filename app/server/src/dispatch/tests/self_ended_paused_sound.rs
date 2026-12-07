//! A take that ends by itself (its set length) writes the pause-free sound
//! files through the same step Stop uses; Stop afterwards changes nothing.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use super::super::dispatch;
use super::screen_record_terminal::{create_capture, wait_for, wait_for_capture_release};
use super::test_actor;
use crate::state::AppState;
use record_capture::{Capture, CaptureConfig, CaptureOutput};
use record_core::{EventTrack, RecordError, Settings};
use serde_json::json;
use sha2::{Digest, Sha256};

const MIC_MS: u64 = 3_000;
const PAUSE_START_MS: u64 = 500;
const PAUSE_END_MS: u64 = 1_500;

fn fail(error: impl std::fmt::Display) -> RecordError {
    RecordError::new(
        record_core::error_codes::CAPTURE,
        "fake paused take could not be written",
        error.to_string(),
    )
}

#[derive(Clone, Copy)]
enum Mic {
    Whole,
    /// The take has no microphone file at all.
    Absent,
    /// A file that is not a WAV: cutting it must fail without losing the take.
    Broken,
}

/// A backend that returns by itself, as a native capture does at its deadline,
/// after one Pause/Resume pair and with a producer-origin screen source.
struct FakeTimedPausedTake(Mic);

impl Capture for FakeTimedPausedTake {
    fn capture(
        &self,
        cfg: &CaptureConfig,
        _stop: Arc<AtomicBool>,
    ) -> record_core::Result<CaptureOutput> {
        let root = Path::new(
            &cfg.checkpoint
                .as_ref()
                .expect("server start always configures checkpoints")
                .manifest_dir,
        );
        let mut owner = record_recovery::ManifestOwner::open(root).map_err(fail)?;
        let staging = owner.begin_segment(0, 0).map_err(fail)?;
        std::fs::write(&staging, b"fake paused checkpoint").map_err(fail)?;
        owner
            .publish(
                0,
                &staging,
                record_recovery::CheckpointFacts {
                    start_ms: 0,
                    end_ms: PAUSE_START_MS,
                    event_offset_ms: 0,
                    audio_offset_ms: None,
                },
                record_recovery::MediaFacts {
                    duration_ms: PAUSE_START_MS,
                    decoded_video_frames: 1,
                    has_audio: false,
                    width: None,
                    height: None,
                    codec_name: None,
                    avg_frame_rate: None,
                    r_frame_rate: None,
                    color: None,
                },
            )
            .map_err(fail)?;
        owner.pause_start(PAUSE_START_MS).map_err(fail)?;
        owner.pause_end(PAUSE_END_MS).map_err(fail)?;
        let mic_path = Path::new(&cfg.out_dir).join("mic.wav");
        match self.0 {
            Mic::Absent => {}
            Mic::Broken => std::fs::write(&mic_path, b"not a wav file").map_err(fail)?,
            Mic::Whole => {
                let mut wav = hound::WavWriter::create(
                    &mic_path,
                    hound::WavSpec {
                        channels: 1,
                        sample_rate: 48_000,
                        bits_per_sample: 16,
                        sample_format: hound::SampleFormat::Int,
                    },
                )
                .map_err(fail)?;
                for _ in 0..(48 * MIC_MS) {
                    wav.write_sample(1234_i16).map_err(fail)?;
                }
                wav.finalize().map_err(fail)?;
            }
        }
        let staged = Path::new(&cfg.out_dir).join("producer-source.mp4");
        std::fs::write(&staged, b"fake paused source").map_err(fail)?;
        let source = Path::new(&cfg.out_dir).join("source.mp4");
        record_recovery::publish_verified_source(&staged, &source, owner.manifest())
            .map_err(fail)?;
        Ok(CaptureOutput {
            source_video: source.display().to_string(),
            events: EventTrack {
                duration_ms: 2_000,
                screen_w: 2,
                screen_h: 2,
                monitors: vec![],
                cursor: vec![],
                clicks: vec![],
                scrolls: vec![],
                keys: vec![],
                cursor_correlation: Default::default(),
            },
            camera_artifact: None,
            webcam_video: None,
            audio: (!matches!(self.0, Mic::Absent)).then(|| "mic.wav".into()),
            microphone_outcome: record_capture::MicrophoneCaptureOutcome::NotRequested,
            settings: Settings {
                width: 2,
                height: 2,
                fps: 30.0,
                audio_rate: 48_000,
            },
            capture_quality: None,
            verified_media: None,
        })
    }
}

fn wav_ms(path: &Path) -> u64 {
    let wav = hound::WavReader::open(path).unwrap();
    u64::from(wav.duration()) * 1_000 / u64::from(wav.spec().sample_rate)
}

fn digest(path: &Path) -> String {
    format!("{:x}", Sha256::digest(std::fs::read(path).unwrap()))
}

async fn timed_take(state: &AppState, root: &Path, id: &str, mic: Mic) -> PathBuf {
    let project_dir = root.join(format!("{id}.cutproj"));
    let created = dispatch(
        state,
        "project.create",
        json!({"name": id, "dir": project_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let (capture_dir, project_path) = create_capture(&project_dir, id);
    crate::screen_record::start_capture_with_test_backend(
        id.into(),
        Some(2_000),
        30.0,
        false,
        false,
        false,
        None,
        None,
        None,
        None,
        project_dir,
        capture_dir.clone(),
        project_path.clone(),
        capture_dir.join("record.log"),
        move || Ok(Box::new(FakeTimedPausedTake(mic))),
    )
    .unwrap();
    // No Stop is sent: the worker ends the take at its set length.
    wait_for(&project_path).await;
    wait_for_capture_release(id).await;
    let log = std::fs::read_to_string(capture_dir.join("record.log")).unwrap_or_default();
    assert!(
        capture_dir.join("project.json").is_file() && !log.contains("capture failed"),
        "the fake take did not complete: {log} {}",
        std::fs::read_to_string(capture_dir.join("capture.terminal.json")).unwrap_or_default()
    );
    capture_dir
}

#[tokio::test(flavor = "current_thread")]
async fn a_timed_take_that_nobody_stops_gets_its_pause_free_microphone_file() {
    let _capture_lock = crate::screen_record::capture_test_lock().lock().await;
    let temp = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let capture_dir = timed_take(&state, temp.path(), "cap-self-end-no-stop", Mic::Whole).await;
    assert_eq!(
        wav_ms(&capture_dir.join("mic.wav")),
        MIC_MS,
        "original stays whole"
    );
    let paused = capture_dir.join("mic-paused.wav");
    assert!(paused.is_file(), "self-ended take has no mic-paused.wav");
    assert_eq!(
        wav_ms(&paused),
        MIC_MS - (PAUSE_END_MS - PAUSE_START_MS),
        "the pause is cut out of the pause-free file"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn stop_after_a_self_ended_take_keeps_the_same_pause_free_file() {
    let _capture_lock = crate::screen_record::capture_test_lock().lock().await;
    let temp = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let capture_dir = timed_take(&state, temp.path(), "cap-self-end-then-stop", Mic::Whole).await;
    let paused = capture_dir.join("mic-paused.wav");
    assert!(paused.is_file(), "self-ended take has no mic-paused.wav");
    let (original, before) = (digest(&capture_dir.join("mic.wav")), digest(&paused));
    for _ in 0..2 {
        let stopped = dispatch(
            &state,
            "screen_record.stop",
            json!({"capture_id": "cap-self-end-then-stop", "autoedit": false}),
            test_actor(),
        )
        .await;
        assert!(stopped.ok, "{:?}", stopped.error);
        let result = stopped.result.unwrap();
        // Windows reports the verbatim `\\?\` form of the same file.
        assert_eq!(
            std::fs::canonicalize(result["raw_streams"]["mic"].as_str().unwrap()).unwrap(),
            std::fs::canonicalize(&paused).unwrap(),
            "Stop reports the pause-free file"
        );
        assert_eq!(digest(&paused), before, "Stop must not rewrite the file");
        assert_eq!(digest(&capture_dir.join("mic.wav")), original);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_self_ended_paused_take_without_a_microphone_writes_no_sound_file() {
    let _capture_lock = crate::screen_record::capture_test_lock().lock().await;
    let temp = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let capture_dir = timed_take(&state, temp.path(), "cap-self-end-no-mic", Mic::Absent).await;
    assert!(!capture_dir.join("mic.wav").exists());
    assert!(!capture_dir.join("mic-paused.wav").exists());
    assert!(!capture_dir.join("system-paused.wav").exists());
}

/// The take is saved first; a sound file that cannot be cut is logged and left
/// for Stop to report, exactly as before the worker wrote these files.
#[tokio::test(flavor = "current_thread")]
async fn a_pause_free_sound_failure_does_not_lose_a_self_ended_take() {
    let _capture_lock = crate::screen_record::capture_test_lock().lock().await;
    let temp = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let capture_dir = timed_take(&state, temp.path(), "cap-self-end-bad-mic", Mic::Broken).await;
    assert!(capture_dir.join("project.json").is_file());
    assert!(!capture_dir.join("mic-paused.wav").exists());
    let log = std::fs::read_to_string(capture_dir.join("record.log")).unwrap();
    assert!(
        log.contains("pause-free sound not written") && !log.contains("capture failed"),
        "{log}"
    );
    let stopped = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": "cap-self-end-bad-mic", "autoedit": false}),
        test_actor(),
    )
    .await;
    assert!(!stopped.ok, "Stop must still report the unreadable sound");
}
