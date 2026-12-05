//! Native PipeWire system-audio capture with per-buffer timestamps for paused takes.
use pipewire as pw;
use pw::properties::properties;
use pw::spa::param::audio::AudioInfoRaw;
use record_core::{error_codes, RecordError, Result};
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{BufWriter, Seek, Write};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::linux_system_audio_target::default_sink_target;
use crate::mic::RollingAudioLevel;
use crate::pause_audio::{AudioRestart, AudioRestartAction, AudioSource};
use crate::system_audio_timing::{SystemAudioCapture, SystemAudioTimingTracker};
use crate::system_wav::SystemWavWriter;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u32 = 2;
const BITS_PER_SAMPLE: u16 = 16;
const POLL_INTERVAL: Duration = Duration::from_millis(10);

struct State<W: Write + Seek = BufWriter<File>> {
    format: AudioInfoRaw,
    timing: SystemAudioTimingTracker,
    level: Option<Arc<RollingAudioLevel>>,
    writer: Option<SystemWavWriter<W>>,
    error: Option<String>,
}

fn capture_error(context: &str, error: impl std::fmt::Display) -> RecordError {
    RecordError::new(error_codes::CAPTURE, context, error.to_string()).with_action(
        "ensure PipeWire is running in the logged-in desktop session and a default audio sink is available",
    )
}

fn io_error(context: &str, error: impl std::fmt::Display) -> RecordError {
    RecordError::new(error_codes::IO, context, error.to_string())
}

#[path = "linux_system_audio_stream.rs"]
mod native_stream;
#[path = "linux_system_audio_packet.rs"]
mod packet;
use native_stream::NativeStream;
#[cfg(test)]
use packet::{packet_samples, record_packet, record_packet_with_pause_gate};

fn system_audio_properties(sink: &str) -> pw::properties::PropertiesBox {
    let mut properties = properties! {
        *pw::keys::MEDIA_TYPE => "Audio",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Screen",
        *pw::keys::NODE_LATENCY => "1024/48000",
        // An input stream names a sink only when it requests the sink monitor.
        // Without this property, WirePlumber may select the default microphone.
        "stream.capture.sink" => "true",
    };
    properties.insert("target.object", sink);
    properties
}

/// Capture the default PipeWire sink monitor to a 48 kHz stereo WAV.
///
pub fn capture_system_pipewire(
    path: &Path,
    duration_ms: Option<u64>,
    stop: Arc<AtomicBool>,
    capture_started: Instant,
) -> Result<SystemAudioCapture> {
    capture_system_pipewire_with_optional_level(
        path,
        duration_ms,
        stop,
        capture_started,
        None,
        None,
    )
}

/// Capture through the already-selected PipeWire monitor while feeding the
/// supplied level from its `process` callback. This does not create another
/// PipeWire stream or alter the persisted WAV contract.
pub fn capture_system_pipewire_with_level(
    path: &Path,
    duration_ms: Option<u64>,
    stop: Arc<AtomicBool>,
    capture_started: Instant,
    level: Arc<RollingAudioLevel>,
) -> Result<SystemAudioCapture> {
    capture_system_pipewire_with_optional_level(
        path,
        duration_ms,
        stop,
        capture_started,
        Some(level),
        None,
    )
}

/// Capture the monitor only within admitted intervals of the shared take.
pub fn capture_system_pipewire_with_pause_gate(
    path: &Path,
    duration_ms: Option<u64>,
    stop: Arc<AtomicBool>,
    capture_started: Instant,
    level: Option<Arc<RollingAudioLevel>>,
    pause_gate: Option<crate::PauseGate>,
) -> Result<SystemAudioCapture> {
    capture_system_pipewire_with_optional_level(
        path,
        duration_ms,
        stop,
        capture_started,
        level,
        pause_gate,
    )
}

fn capture_system_pipewire_with_optional_level(
    path: &Path,
    duration_ms: Option<u64>,
    stop: Arc<AtomicBool>,
    capture_started: Instant,
    level: Option<Arc<RollingAudioLevel>>,
    pause_gate: Option<crate::PauseGate>,
) -> Result<SystemAudioCapture> {
    let parent = path.parent().ok_or_else(|| {
        io_error(
            "reserve system audio staging",
            "system audio path has no parent",
        )
    })?;
    let (part, writer) = packet::stage_wav(parent, pause_gate.is_some()).map_err(|_| {
        io_error(
            "create system audio",
            "The system sound file could not be created.",
        )
    })?;

    let result = (|| -> Result<SystemAudioCapture> {
        pw::init();
        let cycle_time = packet::has_capture_cycle_time();
        if let (Some(level), Some(gate)) = (&level, &pause_gate) {
            level.bind_pause_gate(gate, crate::RecordingStream::SystemAudio);
        }
        let mainloop = pw::main_loop::MainLoopRc::new(None)
            .map_err(|error| capture_error("create PipeWire main loop", error))?;
        let context = pw::context::ContextRc::new(&mainloop, None)
            .map_err(|error| capture_error("create PipeWire context", error))?;
        let core = context
            .connect_rc(None)
            .map_err(|error| capture_error("connect PipeWire", error))?;
        let sink = default_sink_target(&core, &mainloop)
            .map_err(|error| capture_error("resolve PipeWire default audio sink", error))?;

        let state = Rc::new(RefCell::new(State {
            format: AudioInfoRaw::new(),
            timing: SystemAudioTimingTracker::default(),
            level,
            writer: Some(writer),
            error: None,
        }));
        let source = Rc::new(AudioSource::default());
        let native = Rc::new(RefCell::new(Some(NativeStream::open(
            core.clone(),
            &sink,
            state.clone(),
            mainloop.downgrade(),
            capture_started,
            pause_gate.clone(),
            source.clone(),
            cycle_time,
            false,
        )?)));
        let restart = RefCell::new(AudioRestart::default());

        let deadline = duration_ms
            .and_then(|duration| capture_started.checked_add(Duration::from_millis(duration)));
        let weak = mainloop.downgrade();
        let mainloop_for_timer = mainloop.clone();
        let native_for_timer = native.clone();
        let gate_for_timer = pause_gate.clone();
        let state_for_timer = state.clone();
        let timer = mainloop.loop_().add_timer(move |_| {
            if let Some(gate) = gate_for_timer.as_ref() {
                restart.borrow_mut().poll(
                    gate,
                    crate::RecordingStream::SystemAudio,
                    &source,
                    |action| match action {
                        AudioRestartAction::Retire => {
                            native_for_timer.borrow_mut().take();
                            true
                        }
                        AudioRestartAction::Reopen => {
                            state_for_timer.borrow_mut().format = AudioInfoRaw::new();
                            match NativeStream::open(
                                core.clone(),
                                &sink,
                                state_for_timer.clone(),
                                mainloop_for_timer.downgrade(),
                                capture_started,
                                gate_for_timer.clone(),
                                source.clone(),
                                cycle_time,
                                true,
                            ) {
                                Ok(stream) => {
                                    *native_for_timer.borrow_mut() = Some(stream);
                                    true
                                }
                                Err(_) => false,
                            }
                        }
                    },
                );
            }
            if source.failed() {
                native_for_timer.borrow_mut().take();
            }
            if stop.load(Ordering::Relaxed)
                || deadline.is_some_and(|deadline| Instant::now() >= deadline)
            {
                if let Some(mainloop) = weak.upgrade() {
                    mainloop.quit();
                }
            }
        });
        timer
            .update_timer(Some(POLL_INTERVAL), Some(POLL_INTERVAL))
            .into_result()
            .map_err(|error| capture_error("arm PipeWire system-audio timer", error))?;
        mainloop.run();

        drop(timer);
        if let Some(stream) = native.borrow_mut().take() {
            stream.disconnect()?;
        }
        let mut state = state.borrow_mut();
        if let Some(error) = state.error.take() {
            return Err(capture_error("capture PipeWire system audio", error));
        }
        let timing = state.timing.first_packet_offset_ms();
        state
            .writer
            .take()
            .ok_or_else(|| io_error("finalize system audio", "WAV writer was unavailable"))?
            .finalize()
            .map_err(|_| {
                io_error(
                    "finalize system audio",
                    "The system sound file could not be finished.",
                )
            })?;
        record_recovery::publish_new_synced(&part, path)
            .map_err(|error| io_error("publish system audio", error))?;
        Ok(SystemAudioCapture {
            path: path.to_string_lossy().into_owned(),
            first_packet_offset_ms: timing,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

#[cfg(test)]
#[path = "linux_system_audio_tests.rs"]
mod tests;
