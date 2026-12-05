use super::{packet_samples, record_packet, record_packet_with_pause_gate, State};
use crate::system_audio_timing::SystemAudioTimingTracker;
use std::fs::File;
use std::io::BufWriter;
use std::time::Duration;

fn state() -> State {
    let path = tempfile::NamedTempFile::new().unwrap();
    let writer = super::SystemWavWriter::new(
        BufWriter::new(File::create(path.path()).unwrap()),
        hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
        true,
    )
    .unwrap();
    State {
        format: Default::default(),
        timing: SystemAudioTimingTracker::default(),
        level: None,
        writer: Some(writer),
        error: None,
    }
}

#[test]
fn first_nonempty_pipewire_packet_keeps_a_delayed_capture_clock_offset() {
    let mut state = state();
    assert_eq!(packet_samples(&[]), None, "empty buffers are not packets");
    record_packet(&mut state, &[0, 0, 1, 0], Duration::from_millis(2_350)).unwrap();
    assert_eq!(state.timing.first_packet_offset_ms(), Some(2_350));
}

#[test]
fn malformed_packet_cannot_create_timing_or_wav_samples() {
    let mut state = state();
    assert!(record_packet(&mut state, &[0], Duration::ZERO).is_err());
    assert_eq!(state.timing.first_packet_offset_ms(), None);
}

#[test]
fn valid_pipewire_packet_feeds_the_caller_owned_level() {
    let level = std::sync::Arc::new(crate::mic::RollingAudioLevel::new());
    let mut state = state();
    state.level = Some(level.clone());

    record_packet(&mut state, &[0, 0, 0, 128], Duration::ZERO).unwrap();

    assert_eq!(state.timing.first_packet_offset_ms(), Some(0));
    assert_eq!(level.snapshot().peak_dbfs, Some(0.0));
}

#[test]
fn paused_pipewire_packet_leaves_meter_empty() {
    let mut coordinator = crate::PauseStreamCoordinator::new(
        crate::SelectedCaptureStreams::new(false, true, false, false),
        None,
    );
    coordinator.start();
    coordinator.request_pause_at(std::time::Instant::now());
    let gate = coordinator.pause_gate();
    assert!(gate.is_paused());

    let mut state = state();
    let level = std::sync::Arc::new(crate::RollingAudioLevel::new());
    state.level = Some(level.clone());
    let now = std::time::Instant::now();
    record_packet_with_pause_gate(
        &mut state,
        &[0, 0, 0, 128],
        now,
        now,
        Some(&gate),
        None,
        None,
    )
    .unwrap();

    let snapshot = level.snapshot();
    assert_eq!(
        (snapshot.peak_dbfs, snapshot.sample_age_ms),
        (None, None),
        "paused input must leave no level or sample age"
    );
    assert!(
        level.has_received_packet(),
        "the worker can still acknowledge Pause"
    );
}

#[test]
fn system_audio_input_explicitly_selects_the_named_sink_monitor() {
    let sink = "alsa_output.test-owned.iec958-stereo";
    let properties = super::system_audio_properties(sink);
    assert_eq!(properties.get("media.type"), Some("Audio"));
    assert_eq!(properties.get("media.category"), Some("Capture"));
    assert_eq!(properties.get("target.object"), Some(sink));
    assert_eq!(properties.get("stream.capture.sink"), Some("true"));
    assert_eq!(properties.get("node.latency"), Some("1024/48000"));
}
