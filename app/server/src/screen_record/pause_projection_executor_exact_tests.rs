use std::path::Path;

use record_core::{
    CaptureCadence, CursorCoordinateSource, CursorCoordinateState, CursorCorrelation, EventTrack,
    FrameRate, Monitor, Settings,
};
use record_recovery::{
    CheckpointSequenceRange, DurableStateTransition, RecordingSessionIntent,
    RecordingSessionJournalFile, RecordingSessionState, RecordingStream, SealedRun,
    SessionTerminal, StreamFragment, StreamFragmentFacts, TerminalDisposition,
};
use sha2::{Digest, Sha256};

use super::super::pause_projection::SealedLegacyProjectionRun;
use super::execute_frame_grid_pause_projection;
use super::stager::FrameGridPauseProjectionSourceStager;
use super::types::{
    PauseProjectionArtifactVerifier, PauseProjectionExecution, PauseProjectionResult,
    ProjectionMediaFacts, VerifiedPauseProjectionSource,
};

const CAPTURE_ID: &str = "pause-exact";

#[test]
fn pause_projection_refusal_does_not_publish_private_error_text() {
    let error = super::invalid("/private/MARKER_PAUSE_ROOT MARKER_PAUSE_DETAIL");
    let reply = serde_json::to_string(&error).unwrap();
    assert!(!reply.contains("MARKER_PAUSE_ROOT"));
    assert!(!reply.contains("MARKER_PAUSE_DETAIL"));
    assert!(reply.contains("The paused recording could not be prepared."));
}

struct Fixture {
    _temp: tempfile::TempDir,
    root: record_recovery::CaptureRoot,
    capture: std::path::PathBuf,
    journal: record_recovery::RecordingSessionJournal,
    event_runs: Vec<SealedLegacyProjectionRun>,
    verifier: StrictFakeVerifier,
}

impl Fixture {
    fn execute(
        &self,
        stager: &mut StrictFakeStager,
    ) -> Result<PauseProjectionResult, cut_core::CutError> {
        execute_frame_grid_pause_projection(
            &self.root,
            CAPTURE_ID,
            &self.journal,
            &self.event_runs,
            &self.verifier,
            stager,
        )
    }
}

struct StrictFakeVerifier {
    first_duration_ms: u64,
    output_frames: u64,
}

impl PauseProjectionArtifactVerifier for StrictFakeVerifier {
    fn verify(&self, path: &Path) -> Result<ProjectionMediaFacts, cut_core::CutError> {
        let (duration_ms, frames, fps) = match path.file_name().and_then(|name| name.to_str()) {
            Some("source.mp4") => (200, self.output_frames, rate()),
            Some("run-0.mp4") => (
                self.first_duration_ms,
                3,
                FrameRate::new(3000, self.first_duration_ms).unwrap(),
            ),
            Some("run-1.mp4") => (100, 3, rate()),
            _ => panic!("unexpected probe path: {}", path.display()),
        };
        Ok(ProjectionMediaFacts {
            duration_ms,
            decoded_video_frames: frames,
            has_audio: false,
            avg_frame_rate: Some(fps),
            r_frame_rate: Some(fps),
        })
    }
}

#[derive(Default)]
struct StrictFakeStager {
    calls: usize,
    spans: Vec<record_recovery::FrameGridStitchSpan>,
}

impl FrameGridPauseProjectionSourceStager for StrictFakeStager {
    fn stage_frame_grid(
        &mut self,
        _capture_dir: &Path,
        sources: &[VerifiedPauseProjectionSource],
        grid: &record_recovery::FrameGridStitchPlan,
        output: &Path,
    ) -> Result<(), cut_core::CutError> {
        assert_eq!(sources.len(), 2);
        assert_eq!(grid.output_frame_rate, rate());
        assert_eq!(grid.output_frame_count, 6);
        self.calls += 1;
        self.spans.clone_from(&grid.spans);
        std::fs::write(output, b"strict compact source").unwrap();
        Ok(())
    }
}

fn fixture() -> Fixture {
    fixture_with_first_duration(100)
}

fn fixture_with_first_duration(first_duration_ms: u64) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = record_recovery::CaptureRoot::for_project(temp.path()).unwrap();
    let capture = root.create_capture_dir(CAPTURE_ID).unwrap();
    let screen = capture.join("screen");
    std::fs::create_dir(&screen).unwrap();
    let first = b"sealed-first";
    let second = b"sealed-second";
    std::fs::write(screen.join("run-0.mp4"), first).unwrap();
    std::fs::write(screen.join("run-1.mp4"), second).unwrap();
    let intent = RecordingSessionIntent::new(
        "exact-pause-session",
        1,
        100,
        30.0,
        None,
        false,
        "opaque-target",
        vec![RecordingStream::ScreenVideo],
    )
    .with_capture_cadence(CaptureCadence::from_server_fps(30.0).unwrap());
    let mut journal = RecordingSessionJournalFile::create_new(&root, CAPTURE_ID, intent).unwrap();
    journal
        .append_transition(transition(0, RecordingSessionState::Started, 0, 1))
        .unwrap();
    journal
        .seal_run(run(0, 0, first_duration_ms, first))
        .unwrap();
    journal
        .append_transition(transition(1, RecordingSessionState::Paused, 100, 200))
        .unwrap();
    journal
        .append_transition(transition(2, RecordingSessionState::Resumed, 100, 1_200))
        .unwrap();
    journal.seal_run(run(1, 100, 100, second)).unwrap();
    journal
        .append_transition(transition(3, RecordingSessionState::Stopping, 200, 1_300))
        .unwrap();
    journal
        .seal_terminal(SessionTerminal {
            disposition: TerminalDisposition::Completed,
            logical_end_ms: 200,
            observed_unix_ms: 1_301,
        })
        .unwrap();
    Fixture {
        _temp: temp,
        verifier: StrictFakeVerifier {
            first_duration_ms,
            output_frames: 6,
        },
        root,
        capture,
        journal: journal.journal().clone(),
        event_runs: vec![
            SealedLegacyProjectionRun::new(0, 0, 100, settings(), events(100)),
            SealedLegacyProjectionRun::new(1, 100, 200, settings(), events(100)),
        ],
    }
}

fn run(sequence: u64, logical_start_ms: u64, media_duration_ms: u64, bytes: &[u8]) -> SealedRun {
    let checkpoint = sequence;
    let fps = FrameRate::new(3000, media_duration_ms).unwrap();
    SealedRun {
        sequence,
        observed_start_ms: logical_start_ms + 10,
        observed_end_ms: logical_start_ms + 110,
        logical_start_ms,
        logical_end_ms: logical_start_ms + 100,
        checkpoints: CheckpointSequenceRange {
            first: checkpoint,
            last: checkpoint,
        },
        fragments: vec![StreamFragment {
            stream: RecordingStream::ScreenVideo,
            checkpoint_sequence: Some(checkpoint),
            stream_sequence: 0,
            artifact: format!("screen/run-{checkpoint}.mp4"),
            bytes: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
            facts: StreamFragmentFacts {
                start_offset_ms: 0,
                end_offset_ms: 100,
                media_duration_ms,
                decoded_video_frames: Some(3),
                avg_frame_rate: Some(fps),
                r_frame_rate: Some(fps),
            },
        }],
    }
}

fn transition(
    sequence: u64,
    state: RecordingSessionState,
    logical_offset_ms: u64,
    observed_unix_ms: u64,
) -> DurableStateTransition {
    DurableStateTransition {
        sequence,
        state,
        logical_offset_ms,
        observed_unix_ms,
    }
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).unwrap()
}

fn settings() -> Settings {
    Settings {
        width: 640,
        height: 360,
        fps: 30.0,
        audio_rate: 48_000,
    }
}

fn events(duration_ms: u64) -> EventTrack {
    EventTrack {
        duration_ms,
        screen_w: 640,
        screen_h: 360,
        monitors: vec![Monitor {
            id: 1,
            x: 0,
            y: 0,
            w: 640,
            h: 360,
            primary: true,
        }],
        cursor: vec![],
        clicks: vec![],
        scrolls: vec![],
        keys: vec![],
        cursor_correlation: CursorCorrelation {
            source: CursorCoordinateSource::RdevinAbsolute,
            state: CursorCoordinateState::Exact,
            exact_clicks: 0,
            held_clicks: 0,
            approximate_clicks: 0,
            unavailable_clicks: 0,
            max_metadata_age_ms: Some(16),
            detail: Some("exact projection fixture".into()),
        },
    }
}

#[test]
fn publishes_only_after_strict_grid_output_proof_and_retries_idempotently() {
    let fixture = fixture();
    let mut stager = StrictFakeStager::default();
    let first = fixture.execute(&mut stager).unwrap();
    let source = std::fs::read(fixture.capture.join("source.mp4")).unwrap();
    assert_eq!(source, b"strict compact source");
    let second = fixture.execute(&mut stager).unwrap();
    assert_eq!(first.execution, PauseProjectionExecution::Published);
    assert_eq!(second.execution, PauseProjectionExecution::AlreadyComplete);
    assert_eq!(first.source_duration_ms, 200);
    assert_eq!(stager.calls, 1);
    assert_eq!(
        std::fs::read(fixture.capture.join("source.mp4")).unwrap(),
        source
    );
}

#[test]
fn frame_grid_projection_records_probed_media_cadence_and_roundtrips_through_private_capture_output(
) {
    let fixture = fixture();
    let mut stager = StrictFakeStager::default();
    let first = fixture.execute(&mut stager).unwrap();
    assert_eq!(first.execution, PauseProjectionExecution::Published);

    let project_bytes = std::fs::read(fixture.capture.join("project.json")).unwrap();
    let project: record_core::RecordingProject = serde_json::from_slice(&project_bytes).unwrap();
    let probed = project
        .capture_cadence
        .as_ref()
        .and_then(|cadence| cadence.probed_media.as_ref())
        .expect(
            "paused take project.json must record probed_media cadence so Result shows its length",
        );
    assert_eq!(probed.duration_ms, Some(200));
    assert_eq!(probed.decoded_video_frames, Some(6));
    assert_eq!(probed.avg_frame_rate, Some(rate()));
    assert_eq!(probed.r_frame_rate, Some(rate()));

    let capture_output = record_capture::CaptureOutput {
        source_video: project.source_video.clone(),
        events: project.events.clone(),
        camera_artifact: None,
        webcam_video: None,
        audio: None,
        microphone_outcome: record_capture::MicrophoneCaptureOutcome::NotRequested,
        settings: project.settings,
        capture_quality: None,
        verified_media: Some(record_recovery::MediaFacts {
            duration_ms: probed.duration_ms.unwrap(),
            decoded_video_frames: probed.decoded_video_frames.unwrap(),
            has_audio: false,
            width: None,
            height: None,
            codec_name: None,
            avg_frame_rate: probed.avg_frame_rate,
            r_frame_rate: probed.r_frame_rate,
            color: None,
        }),
    };
    let prepublished_check = capture_output
        .into_project_with_capture_cadence(CaptureCadence::from_server_fps(30.0).unwrap());
    assert_eq!(
        serde_json::to_vec_pretty(&prepublished_check).unwrap(),
        project_bytes,
        "CaptureOutput round-trip must match prepublished project.json byte-for-byte"
    );

    let second = fixture.execute(&mut stager).unwrap();
    assert_eq!(second.execution, PauseProjectionExecution::AlreadyComplete);
    assert_eq!(stager.calls, 1);
}

#[path = "pause_projection_executor_tests.rs"]
mod publication;
