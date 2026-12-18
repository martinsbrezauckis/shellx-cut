use super::stream_callback::WasapiClock;
use super::wav::{append_captured_samples, MicPacketTime, PendingMicSamples};
use crate::{PauseStreamCoordinator, SelectedCaptureStreams};
use std::time::{Duration, Instant};

#[test]
fn repeated_callback_positions_keep_every_stereo_frame() {
    let start = Instant::now();
    let mut coordinator = PauseStreamCoordinator::new(SelectedCaptureStreams::screen_only(), None);
    let gate = coordinator.pause_gate();
    coordinator.start_at(start);
    let mut pending = PendingMicSamples::default();
    let mut clock = WasapiClock::new(start);
    let mut expected = Vec::new();
    for index in 0..100 {
        // GetPosition starts at zero and repeats for pairs of callbacks.
        // GetBuffer advances every 480 frames with occasional 1.5 ms jitter.
        let first = 212_092_000_000;
        let us = index * 10_000;
        let capture = first + us + if index % 7 == 4 { 1500 } else { 0 };
        let callback = if index == 0 {
            0
        } else {
            first + us + (index % 2) * 10_000 + 9000
        };
        let received_at = start + Duration::from_micros(us + 20_000);
        let captured_at = clock.project(capture, callback, received_at, |a, b| {
            a.checked_sub(*b).map(Duration::from_micros)
        });
        let packet = [index as i16 + 1; 960];
        expected.extend(packet);
        append_captured_samples(
            &mut pending,
            &packet,
            192_000,
            Some(&gate),
            MicPacketTime {
                origin: start,
                captured_at,
                received_at,
                generation: 0,
                source: None,
                channels: 2,
                rate: 48_000,
            },
            |sample| *sample,
            |_, _| {},
        );
    }
    assert_eq!(pending.samples.len(), expected.len());
    assert!(pending.gaps.is_empty());
    assert_eq!(pending.samples, expected);
}

#[test]
fn unusable_capture_ticks_never_become_a_future_or_repeated_timestamp() {
    let start = Instant::now();
    let mut clock = WasapiClock::new(start);
    let at = |ms| start + Duration::from_millis(ms);
    let mut project = |capture, callback, delivery| {
        clock.project(capture, callback, at(delivery), |a: &u64, b| {
            a.checked_sub(*b).map(Duration::from_millis)
        })
    };
    assert_eq!(project(0, 0, 10), None);
    assert_eq!(project(0, 9010, 10), None);
    assert_eq!(project(9000, 0, 10), Some(start));
    assert_eq!(project(9000, 9010, 10), None);
    assert_eq!(project(8990, 9020, 20), None);
    assert_eq!(project(9999, 0, 25), None);
    assert_eq!(project(9010, 9009, 30), Some(at(10)));
}

#[test]
fn delayed_packet_uses_capture_time_at_resume_and_preserves_real_gaps() {
    use crate::{BoundaryRequestResult, RecordingStream, StreamAcknowledgement};
    let start = Instant::now();
    let mut coordinator = PauseStreamCoordinator::new(SelectedCaptureStreams::screen_only(), None);
    let gate = coordinator.pause_gate();
    coordinator.start_at(start);
    let at = |ms| start + Duration::from_millis(ms);
    let BoundaryRequestResult::Issued(pause) = coordinator.request_pause_at(at(10)) else {
        panic!("pause");
    };
    coordinator.acknowledge_at(
        StreamAcknowledgement::PauseSealed {
            stream: RecordingStream::ScreenVideo,
            generation: pause.generation,
        },
        at(10),
    );
    let BoundaryRequestResult::Issued(resume) = coordinator.request_resume_at(at(20)) else {
        panic!("resume");
    };
    coordinator.acknowledge_at(
        StreamAcknowledgement::ResumeReady {
            stream: RecordingStream::ScreenVideo,
            generation: resume.generation,
        },
        at(20),
    );
    let origin = gate.audio_active_since().unwrap() - Duration::from_millis(20);
    let mut pending = PendingMicSamples::default();
    let mut clock = WasapiClock::new(origin);
    let mut captured = |ms: u64| {
        clock.project(
            10_000 + ms,
            0,
            origin + Duration::from_secs(5),
            |a: &u64, b| a.checked_sub(*b).map(Duration::from_millis),
        )
    };
    let push = |pending: &mut PendingMicSamples, generation, captured_at, pcm: &[i16]| {
        append_captured_samples(
            pending,
            pcm,
            64,
            Some(&gate),
            MicPacketTime {
                origin,
                captured_at,
                received_at: origin + Duration::from_secs(5),
                generation,
                source: None,
                channels: 1,
                rate: 1000,
            },
            |sample| *sample,
            |samples, _| assert!(!samples.contains(&99)),
        )
    };
    assert_eq!(captured(0), Some(origin));
    assert!(!push(&mut pending, 0, captured(15), &[99; 3]));
    assert!(!push(&mut pending, 0, captured(15), &[99; 3]));
    assert!(push(&mut pending, 0, captured(18), &[99, 99, 1, 2]));
    assert!(push(&mut pending, 0, captured(30), &[3, 4]));
    pending.stream_generation += 1;
    assert!(!push(&mut pending, 0, captured(32), &[99, 99]));
    assert!(push(&mut pending, 1, captured(33), &[5, 6]));
    assert_eq!(pending.samples, [1, 2, 3, 4, 5, 6]);
    assert_eq!(pending.gaps, [(0, 20), (2, 8), (4, 1)]);
}

#[test]
fn isolated_capture_qpc_excursion_keeps_both_packets_intact() {
    let start = Instant::now();
    let mut coordinator = PauseStreamCoordinator::new(SelectedCaptureStreams::screen_only(), None);
    let gate = coordinator.pause_gate();
    coordinator.start_at(start);
    let mut pending = PendingMicSamples::default();
    let mut clock = WasapiClock::new(start);
    let mut expected = Vec::new();
    for index in 0..88 {
        // Measured GetBuffer QPC (100 ns ticks) on a continuous 480-frame
        // stream. Two adjacent intervals were 12.2876 ms and 7.7192 ms.
        let capture = match index {
            84 => 2_370_644_013_707,
            85 => 2_370_644_136_583,
            86 => 2_370_644_213_775,
            87 => 2_370_644_313_516,
            _ => 2_370_635_613_667 + index * 100_000,
        };
        let received_at = start + Duration::from_millis(index * 10 + 20);
        let captured_at = clock.project(capture, 0, received_at, |a, b| {
            a.checked_sub(*b)
                .map(|ticks| Duration::from_nanos(ticks * 100))
        });
        let packet = [index as i16 + 1; 960];
        expected.extend(packet);
        assert!(append_captured_samples(
            &mut pending,
            &packet,
            192_000,
            Some(&gate),
            MicPacketTime {
                origin: start,
                captured_at,
                received_at,
                generation: 0,
                source: None,
                channels: 2,
                rate: 48_000,
            },
            |sample| *sample,
            |_, _| {},
        ));
    }
    assert!(
        pending.gaps.is_empty(),
        "inserted {:?}, kept {} of {} samples",
        pending.gaps,
        pending.samples.len(),
        expected.len()
    );
    assert_eq!(pending.samples, expected);
}

enum Event {
    Packet(u64, i16),
    Drain,
    Reopen,
    PauseAndResume,
    Untimed(u64, i16),
}

// At 1 kHz each frame is one millisecond. Drain through the real WAV writer,
// including the final Stop or device-loss flush.
fn render(events: &[Event]) -> Vec<i16> {
    let start = Instant::now() + Duration::from_secs(10);
    let mut coordinator = PauseStreamCoordinator::new(SelectedCaptureStreams::screen_only(), None);
    let gate = coordinator.pause_gate();
    coordinator.start_at(start);
    let mut pending = PendingMicSamples::default();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 1000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
    let mut samples = Vec::new();
    let mut gaps = Vec::new();
    for (index, event) in events.iter().chain([&Event::Drain]).enumerate() {
        match *event {
            Event::Drain => {
                assert!(!pending.drain_into(&mut samples, &mut gaps, index == events.len()));
                super::wav::write_pending_pcm(&mut writer, &samples, &gaps, u64::MAX).unwrap();
                samples.clear();
                gaps.clear();
            }
            Event::Reopen => pending.stream_generation += 1,
            Event::PauseAndResume => {
                use crate::{BoundaryRequestResult, RecordingStream, StreamAcknowledgement};
                let pause_at = start + Duration::from_millis(19);
                let resume_at = start + Duration::from_millis(20);
                let BoundaryRequestResult::Issued(pause) = coordinator.request_pause_at(pause_at)
                else {
                    panic!("pause");
                };
                coordinator.acknowledge_at(
                    StreamAcknowledgement::PauseSealed {
                        stream: RecordingStream::ScreenVideo,
                        generation: pause.generation,
                    },
                    pause_at,
                );
                let BoundaryRequestResult::Issued(resume) =
                    coordinator.request_resume_at(resume_at)
                else {
                    panic!("resume");
                };
                coordinator.acknowledge_at(
                    StreamAcknowledgement::ResumeReady {
                        stream: RecordingStream::ScreenVideo,
                        generation: resume.generation,
                    },
                    resume_at,
                );
            }
            Event::Packet(ms, value) | Event::Untimed(ms, value) => {
                let at = start + Duration::from_millis(ms);
                let generation = pending.stream_generation;
                assert!(append_captured_samples(
                    &mut pending,
                    &[value; 10],
                    2000,
                    Some(&gate),
                    MicPacketTime {
                        origin: start,
                        captured_at: matches!(event, Event::Packet(..)).then_some(at),
                        received_at: at,
                        generation,
                        source: None,
                        channels: 1,
                        rate: 1000,
                    },
                    |sample| *sample,
                    |_, _| {},
                ));
            }
        }
    }
    writer.finalize().unwrap();
    bytes.set_position(0);
    hound::WavReader::new(bytes)
        .unwrap()
        .samples::<i16>()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn repeated_excursions_across_writer_drains_preserve_pcm_and_source_silence() {
    use Event::*;
    let pcm = render(&[
        Packet(0, 1),
        Packet(13, 2),
        Drain,
        Packet(20, 3),
        Packet(33, 4),
        Drain,
        Packet(40, 0),
        Packet(50, 5),
    ]);
    assert_eq!(pcm, [1, 2, 3, 4, 0, 5].map(|v| [v; 10]).concat());
}

#[test]
fn stop_timeout_and_permanent_discontinuities_keep_the_gap() {
    use Event::*;
    let first = [[1; 10].as_slice(), &[0; 3], &[2; 10]].concat();
    assert_eq!(render(&[Packet(0, 1), Packet(13, 2)]), first);
    assert_eq!(render(&[Packet(0, 1), Packet(13, 2), Drain]), first);
    assert_eq!(render(&[Packet(0, 1), Packet(13, 2), Drain, Drain]), first);
    assert_eq!(
        render(&[Packet(0, 1), Packet(13, 2), Drain, Packet(23, 3)]),
        [first.as_slice(), &[3; 10]].concat()
    );
    assert_eq!(
        render(&[Packet(0, 1), Packet(20, 2), Packet(30, 3)]),
        [1, 0, 2, 3].map(|v| [v; 10]).concat()
    );
}

#[test]
fn a_new_stream_opening_or_untimed_packet_cannot_cancel_a_gap() {
    use Event::*;
    let first = [[1; 10].as_slice(), &[0; 3], &[2; 10]].concat();
    assert_eq!(
        render(&[Packet(0, 1), Packet(13, 2), Reopen, Packet(20, 3)]),
        [first.as_slice(), &[3; 7]].concat()
    );
    assert_eq!(
        render(&[Packet(0, 1), Packet(13, 2), PauseAndResume, Packet(20, 3)]),
        [first.as_slice(), &[3; 7]].concat()
    );
    assert_eq!(
        render(&[Packet(0, 1), Packet(13, 2), Untimed(20, 3)]),
        [first.as_slice(), &[3; 10]].concat()
    );
}
