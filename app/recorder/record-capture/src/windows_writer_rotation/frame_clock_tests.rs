//! The screen writer's admission order: a frame the gate refuses is never sent.

use std::time::{Duration, Instant};

use super::*;
use crate::{
    PauseStreamCoordinator, RecordingStream, SelectedCaptureStreams, StreamAcknowledgement,
};

const HNS_PER_MS: i64 = 10_000;
const ORIGIN_HNS: i64 = 50_000_000;

fn at(start: Instant, ms: u64) -> Instant {
    start + Duration::from_millis(ms)
}

fn native(ms: i64) -> Option<i64> {
    Some(ORIGIN_HNS + ms * HNS_PER_MS)
}

fn clock(start: Instant) -> GateFrameClock {
    GateFrameClock {
        sampled_at: start,
        qpc: QpcCaptureOrigin::from_sample(10_000_000, ORIGIN_HNS, ORIGIN_HNS, Duration::ZERO)
            .unwrap(),
    }
}

fn coordinator() -> PauseStreamCoordinator {
    PauseStreamCoordinator::new(
        SelectedCaptureStreams::new(false, false, false, false),
        None,
    )
}

/// How many times the pixel send ran for this callback.
fn sends(
    clock: &GateFrameClock,
    gate: &PauseGate,
    establishes_origin: bool,
    native: Option<i64>,
) -> u32 {
    let mut sent = 0;
    admit_then(
        Some(clock),
        Some(gate),
        establishes_origin,
        native,
        None,
        || sent += 1,
    );
    sent
}

fn acknowledge_pause(owner: &mut PauseStreamCoordinator, generation: u64, when: Instant) {
    owner.acknowledge_at(
        StreamAcknowledgement::PauseSealed {
            stream: RecordingStream::ScreenVideo,
            generation,
        },
        when,
    );
}

#[test]
fn closed_gate_sends_nothing_and_an_open_gate_sends() {
    let start = Instant::now();
    let mut owner = coordinator();
    let gate = owner.pause_gate();
    let clock = clock(start);
    // Preparing is closed.
    assert_eq!(sends(&clock, &gate, false, native(10)), 0);
    owner.start_at(at(start, 100));
    assert_eq!(sends(&clock, &gate, false, native(200)), 1);
    owner.request_pause_at(at(start, 300));
    // Captured before the press and delivered after the close: still refused.
    assert_eq!(sends(&clock, &gate, false, native(290)), 0);
    assert_eq!(sends(&clock, &gate, false, native(400)), 0);
    assert_eq!(sends(&clock, &gate, false, None), 0);
}

#[test]
fn a_late_frame_stamped_inside_a_pause_is_dropped_after_resume() {
    let start = Instant::now();
    let mut owner = coordinator();
    let gate = owner.pause_gate();
    let clock = clock(start);
    owner.start_at(at(start, 100));
    owner.request_pause_at(at(start, 300));
    acknowledge_pause(&mut owner, 1, at(start, 320));
    owner.request_resume_at(at(start, 1_000));
    owner.acknowledge_at(
        StreamAcknowledgement::ResumeReady {
            stream: RecordingStream::ScreenVideo,
            generation: 2,
        },
        at(start, 1_100),
    );
    assert!(!gate.is_paused(), "the fixture must be open again");
    assert_eq!(sends(&clock, &gate, false, native(600)), 0);
    assert_eq!(sends(&clock, &gate, false, native(1_099)), 0);
    assert_eq!(sends(&clock, &gate, false, native(1_150)), 1);
}

#[test]
fn the_takes_first_frame_is_sent_before_the_gate_opens() {
    let start = Instant::now();
    let owner = coordinator();
    let gate = owner.pause_gate();
    assert_eq!(sends(&clock(start), &gate, true, native(10)), 1);
}

#[test]
fn a_first_frame_delivered_after_stop_is_not_sent() {
    let start = Instant::now();
    let owner = coordinator();
    let gate = owner.pause_gate();
    gate.closer().close_terminal_at(at(start, 5));
    assert_eq!(sends(&clock(start), &gate, true, native(10)), 0);
}

#[test]
fn stop_closes_the_send_for_every_later_frame() {
    let start = Instant::now();
    let mut owner = coordinator();
    let gate = owner.pause_gate();
    let clock = clock(start);
    owner.start_at(at(start, 100));
    gate.closer().close_terminal_at(at(start, 300));
    assert_eq!(sends(&clock, &gate, false, native(290)), 0);
    assert_eq!(sends(&clock, &gate, false, native(400)), 0);
}

#[test]
fn resume_holds_only_a_picture_eligible_on_both_clocks() {
    use crate::{windows_first_frame::WindowsFirstFrameAnchor, ResumeCommit};
    use RecordingStream::{MicrophoneAudio, ScreenVideo};

    for (first_ms, eligible_ms) in [(82, 502), (113, 513), (0, 502)] {
        let start = Instant::now();
        let physical = clock(start);
        let callback = at(start, 100);
        let qpc = QpcCaptureOrigin::from_first_frame(native(100).unwrap()).unwrap();
        let (media_start, origin) = WindowsFirstFrameAnchor::new(None)
            .admit_first_frame_with_sample(native(first_ms).unwrap(), callback, Some(qpc))
            .unwrap();
        let mut owner = PauseStreamCoordinator::new(
            SelectedCaptureStreams::new(true, false, false, false),
            None,
        );
        let gate = owner.pause_gate();
        for stream in [ScreenVideo, MicrophoneAudio] {
            owner.register_resume_activation(stream).unwrap();
        }
        owner.start_at(media_start);
        owner.request_pause_at(at(start, 300));
        for stream in [ScreenVideo, MicrophoneAudio] {
            owner.acknowledge_at(
                StreamAcknowledgement::PauseSealed {
                    stream,
                    generation: 1,
                },
                at(start, 310),
            );
        }
        owner.request_resume_at(at(start, 490));
        let opened = at(start, 500);
        for stream in [ScreenVideo, MicrophoneAudio] {
            owner.acknowledge_at(
                StreamAcknowledgement::ResumeReady {
                    stream,
                    generation: 2,
                },
                opened,
            );
        }
        assert_eq!(gate.screen_active_since(), Some(opened));
        let offer = |ms| {
            let stamp = native(ms).unwrap();
            admit_then(
                Some(&physical),
                Some(&gate),
                false,
                Some(stamp),
                Some((media_start, origin)),
                || origin.native_cut(media_start, stamp).unwrap().1,
            )
        };
        // A capped 100 ms callback lag puts physical 480 at media 530.
        assert_eq!(offer(480), None);
        assert_eq!(offer(500), None);
        if first_ms == 113 {
            // A native first timestamp 13 ms ahead of its callback puts
            // physical 502 at media 489, before the private Resume probe.
            let (_, early) = origin
                .native_cut(media_start, native(502).unwrap())
                .unwrap();
            assert_eq!(early, at(start, 489));
            assert!(gate.note_screen_resume_frame(2, early).is_err());
            assert_eq!(offer(502), None);
        }
        assert!(!gate.has_screen_resume_frame(2));
        let first = offer(eligible_ms).unwrap();
        assert!(!gate.note_screen_resume_frame(2, first).unwrap());
        assert!(gate.is_paused());
        gate.report_resume_activation_ready(MicrophoneAudio, 2)
            .unwrap();
        assert!(gate.note_screen_resume_frame(2, first).unwrap());
        let committed = gate
            .commit_resume_picture(ScreenVideo, 2, first, || {
                assert!(gate.is_paused());
                Ok(())
            })
            .unwrap();
        assert!(matches!(committed, ResumeCommit::Admitted(())));
        assert_eq!(gate.last_recording_started_at(), Some(first));
        assert!(!gate.is_paused());
    }
}
