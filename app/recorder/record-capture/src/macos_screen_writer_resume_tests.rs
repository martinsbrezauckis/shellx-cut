//! FX-01: the first picture of a Resume stays in memory until the owner's
//! "pause ended" append has succeeded and the gate admitted it.

use super::*;
use crate::{
    BoundaryRequestResult, PauseStreamCoordinator, RecordingStream, SelectedCaptureStreams,
    StreamAcknowledgement,
};

struct Resumed {
    _coordinator: PauseStreamCoordinator,
    writer: ScreenWriter,
    /// Presentation time of a picture just after the provisional open.
    first_pts: i64,
}

/// A take paused at origin+1 s and resumed: the gate is provisional and a
/// fresh private writer is installed, as the macOS owner does it.
fn provisional_resume(dir: &Path) -> Resumed {
    let origin = Instant::now() - Duration::from_secs(2);
    let at = |ms| origin + Duration::from_millis(ms);
    let mut coordinator = PauseStreamCoordinator::new(SelectedCaptureStreams::screen_only(), None);
    coordinator
        .register_resume_activation(RecordingStream::ScreenVideo)
        .unwrap();
    let gate = coordinator.pause_gate();
    assert!(coordinator.start_at(origin).changed());
    let writer = ScreenWriter::with_pause_gate(
        NativeSegment::new(&dir.join("first.mp4"), 256, 144, 30).unwrap(),
        Some(gate.clone()),
    );
    writer.set_origin(origin);
    let pts_at = |ms| writer.lock().pts_at(at(ms));
    assert!(
        writer.append(&frame(pts_at(500), 30, 0)),
        "ordinary first part"
    );
    let BoundaryRequestResult::Issued(pause) = coordinator.request_pause_at(at(1_000)) else {
        panic!("Pause was not issued");
    };
    writer.request_stop_at(at(1_000));
    let (sealed, boundary) = writer.switch(None).unwrap();
    sealed.finish(boundary.pts_ns).unwrap();
    for &stream in pause.streams() {
        let generation = pause.generation;
        coordinator.acknowledge_at(
            StreamAcknowledgement::PauseSealed { stream, generation },
            at(1_000),
        );
    }
    let BoundaryRequestResult::Issued(resume) = coordinator.request_resume_at(at(1_500)) else {
        panic!("Resume was not issued");
    };
    let next = dir.join("resumed.mp4");
    writer
        .install_after_pause(NativeSegment::new(&next, 256, 144, 30).unwrap(), at(1_500))
        .unwrap();
    for &stream in resume.streams() {
        let generation = resume.generation;
        coordinator.acknowledge_at(
            StreamAcknowledgement::ResumeReady { stream, generation },
            at(1_600),
        );
    }
    let opened = gate.screen_active_since().expect("a provisional open");
    assert!(gate.is_paused(), "no journal edge yet");
    let first_pts = writer.lock().pts_at(opened + Duration::from_millis(50));
    Resumed {
        _coordinator: coordinator,
        writer,
        first_pts,
    }
}

/// Pictures the native writer has accepted (`stats` is valid only after finish).
fn written(writer: &ScreenWriter) -> u64 {
    writer.lock().frames
}

#[test]
fn the_first_picture_of_a_resume_is_not_written_before_the_edge() {
    let dir = tempfile::tempdir().unwrap();
    let resumed = provisional_resume(dir.path());
    let writer = &resumed.writer;
    writer.append(&frame(resumed.first_pts, 30, 1));
    assert!(writer.first_picture_at().is_some(), "the owner can see it");
    assert_eq!(written(writer), 0, "nothing in the private file yet");
    // A later picture during the append does not slip in behind it.
    writer.append(&frame(resumed.first_pts + 33_000_000, 30, 2));
    assert_eq!(written(writer), 0);
}

#[test]
fn a_discarded_first_picture_never_reaches_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let resumed = provisional_resume(dir.path());
    let writer = &resumed.writer;
    writer.append(&frame(resumed.first_pts, 30, 1));
    // Stop won (`None`), or the append failed (`Err`): the owner discards.
    crate::macos_segments::settle_held_picture::<()>(writer, &Ok(None));
    writer.append(&frame(resumed.first_pts + 33_000_000, 30, 2));
    assert_eq!(written(writer), 0);
    assert!(writer.first_picture_at().is_none());
}

#[test]
fn a_failed_append_discards_the_first_picture() {
    let dir = tempfile::tempdir().unwrap();
    let resumed = provisional_resume(dir.path());
    let writer = &resumed.writer;
    writer.append(&frame(resumed.first_pts, 30, 1));
    crate::macos_segments::settle_held_picture::<()>(writer, &Err("journal".into()));
    writer.append(&frame(resumed.first_pts + 33_000_000, 30, 2));
    assert_eq!(written(writer), 0);
    assert!(writer.first_picture_at().is_none());
}

#[test]
fn a_released_first_picture_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let resumed = provisional_resume(dir.path());
    let writer = &resumed.writer;
    writer.append(&frame(resumed.first_pts, 30, 1));
    crate::macos_segments::settle_held_picture(writer, &Ok(Some(())));
    assert_eq!(written(writer), 1, "the first picture is kept, not lost");
    assert_eq!(writer.window().unwrap().frames, 1);
    assert!(writer.append(&frame(resumed.first_pts + 33_000_000, 30, 2)));
    assert_eq!(written(writer), 2, "later pictures flow as usual");
}
