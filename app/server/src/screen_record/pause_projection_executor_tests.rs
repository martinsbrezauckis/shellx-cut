use super::{fixture, fixture_with_first_duration, PauseProjectionExecution, StrictFakeStager};
use record_recovery::RunAwareStitchSpan;
use std::fs;

#[test]
fn rejects_staged_source_with_correct_duration_but_wrong_frame_count() {
    let mut fixture = fixture();
    fixture.verifier.output_frames = 9;
    let mut stager = StrictFakeStager::default();
    assert!(fixture.execute(&mut stager).is_err());
    assert_eq!(stager.calls, 1);
    assert!(!fixture.capture.join("source.mp4").exists());
    assert!(!fixture
        .capture
        .join(".pause-projection.receipt.json")
        .exists());
}

#[test]
fn refuses_hash_drift_before_staging() {
    let fixture = fixture();
    let mut stager = StrictFakeStager::default();
    // Keep the length unchanged so only the digest distinguishes this input.
    fs::write(fixture.capture.join("screen/run-0.mp4"), b"sealed-other").unwrap();
    assert!(fixture.execute(&mut stager).is_err());
    assert_eq!(stager.calls, 0);
    assert!(!fixture.capture.join("source.mp4").exists());
}

#[cfg(unix)]
#[test]
fn refuses_linked_artifacts_before_staging() {
    let fixture = fixture();
    let mut stager = StrictFakeStager::default();
    let source = fixture.capture.join("screen/run-0.mp4");
    let outside = fixture._temp.path().join("outside.mp4");
    fs::rename(&source, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &source).unwrap();
    assert!(fixture.execute(&mut stager).is_err());
    assert_eq!(stager.calls, 0);
    assert!(!fixture.capture.join("source.mp4").exists());
}

#[test]
fn publishes_compact_duration_with_encoder_padding_but_no_pause_padding() {
    let fixture = fixture_with_first_duration(50);
    let mut stager = StrictFakeStager::default();
    let result = fixture.execute(&mut stager).unwrap();
    assert_eq!(result.execution, PauseProjectionExecution::Published);
    assert_eq!(result.source_duration_ms, 200);
    // Three 60 fps frames occupy 50 ms. The grid rounds this to two 30 fps
    // frames, pads one frame, then starts the resumed run immediately.
    assert_eq!(stager.spans.len(), 3);
    let gap = &stager.spans[1];
    assert_eq!(
        gap.span,
        RunAwareStitchSpan::EncoderGapPadding {
            run_sequence: 0,
            logical_start_ms: 50,
            logical_end_ms: 100,
        }
    );
    assert_eq!((gap.start_frame, gap.end_frame), (2, 3));
    assert!(matches!(
        stager.spans[2].span,
        RunAwareStitchSpan::Source {
            run_sequence: 1,
            logical_offset_ms: 100,
            ..
        }
    ));
    assert_eq!(stager.spans[2].start_frame, gap.end_frame);
    let events: record_core::EventTrack =
        serde_json::from_slice(&fs::read(fixture.capture.join("events.json")).unwrap()).unwrap();
    let project: record_core::RecordingProject =
        serde_json::from_slice(&fs::read(fixture.capture.join("project.json")).unwrap()).unwrap();
    assert_eq!(events.duration_ms, 200);
    assert_eq!(project.events.duration_ms, 200);
    assert_eq!(project.source_video, "source.mp4");
}

#[test]
fn retry_completes_after_a_partial_no_replace_failure() {
    let fixture = fixture();
    let mut stager = StrictFakeStager::default();
    let project = fixture.capture.join("project.json");
    let receipt = fixture.capture.join(".pause-projection.receipt.json");
    fs::create_dir(&project).unwrap();
    assert!(fixture.execute(&mut stager).is_err());
    assert!(fixture.capture.join("source.mp4").is_file());
    assert!(fixture.capture.join("events.json").is_file());
    assert!(!receipt.exists());
    fs::remove_dir(&project).unwrap();
    let retried = fixture.execute(&mut stager).unwrap();
    assert_eq!(retried.execution, PauseProjectionExecution::Published);
    assert_eq!(stager.calls, 2);
    assert!(project.is_file());
    assert!(receipt.is_file());
}
