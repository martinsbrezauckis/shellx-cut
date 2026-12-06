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
    admit_then(Some(clock), Some(gate), establishes_origin, native, || {
        sent += 1
    });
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
