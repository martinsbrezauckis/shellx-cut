use super::device::MicStreamControl;
use super::stream_callbacks::{build_input_stream, MicCallbackBuffers, MicCallbackControl};
use super::wav::{discard_unpublished_staging, should_publish_microphone, wav_i16_sample_capacity};
use super::wav_layout::pads_first_packet_offset;
use crate::pause_audio::{AudioRestart, AudioRestartAction};
use crate::RecordingStream;
use cpal::traits::StreamTrait;
use record_core::{error_codes, RecordError, Result};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

mod types;
use types::MicStreamEnd;

const MIC_PENDING_SECONDS: u64 = 2;

pub(super) fn run_stream(
    device: &cpal::Device,
    supported: cpal::SupportedStreamConfig,
    path: &str,
    max_ms: Option<u64>,
    control: MicStreamControl<'_>,
) -> Result<MicStreamEnd> {
    let MicStreamControl {
        stop,
        ready,
        capture_started,
        meter_peak,
        level,
        recording_gate,
        pause_gate,
        wav_layout,
    } = control;
    let fmt = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let channels = config.channels;
    let sample_rate = config.sample_rate.0;
    let max_pending_samples = u64::from(sample_rate)
        .checked_mul(u64::from(channels))
        .and_then(|samples| samples.checked_mul(MIC_PENDING_SECONDS))
        .and_then(|samples| usize::try_from(samples).ok())
        .ok_or_else(|| {
            RecordError::new(
                error_codes::CAPTURE,
                "microphone format",
                "microphone callback buffer size overflowed",
            )
        })?;

    let buffers = MicCallbackBuffers::default();
    let callback = MicCallbackControl {
        ready: Arc::clone(ready),
        capture_started,
        meter_peak,
        level,
        recording_gate,
        pause_gate: pause_gate.clone(),
    };
    let build = || {
        build_input_stream(
            device,
            &config,
            fmt,
            max_pending_samples,
            callback.clone(),
            buffers.clone(),
        )
    };
    let stream = build()?;
    let MicCallbackBuffers {
        pending_samples,
        stream_error,
        first_packet_offset_ms,
        source,
    } = &buffers;
    let sample_capacity = wav_i16_sample_capacity(channels)?;
    let output_path = std::path::Path::new(path);
    let parent = output_path.parent().ok_or_else(|| {
        RecordError::new(
            error_codes::IO,
            "reserve microphone audio staging",
            "microphone audio path has no parent",
        )
    })?;
    let (temp_path, staging) =
        record_recovery::create_staging_file(parent, "mic-wav").map_err(|error| {
            RecordError::new(
                error_codes::IO,
                "reserve microphone audio staging",
                error.to_string(),
            )
        })?;
    let spec = hound::WavSpec {
        channels,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    // Buffered: unbuffered, every 16-bit sample was its own write call (about
    // 96,000 a second for stereo 48 kHz), which costs CPU while recording and
    // time at Stop. A crash loses at most the buffer, about 40 ms of microphone.
    let mut writer = match hound::WavWriter::new(std::io::BufWriter::new(staging), spec) {
        Ok(writer) => writer,
        Err(error) => {
            let _ = std::fs::remove_file(&temp_path);
            return Err(RecordError::new(
                error_codes::IO,
                "create microphone audio",
                error.to_string(),
            ));
        }
    };
    if let Err(error) = stream.play() {
        drop(writer);
        let _ = std::fs::remove_file(&temp_path);
        return Err(RecordError::new(
            error_codes::CAPTURE,
            "start microphone audio",
            error.to_string(),
        ));
    }

    let mut stream = Some(stream);
    let mut restart = AudioRestart::default();
    let mut restart_stream = |stream: &mut Option<cpal::Stream>, device_failed| {
        if let Some(gate) = pause_gate.as_ref() {
            if device_failed && source.has_reopened() {
                source.fail(gate, RecordingStream::MicrophoneAudio);
                drop(stream.take());
            }
            restart.poll(
                gate,
                RecordingStream::MicrophoneAudio,
                source,
                |action| match action {
                    AudioRestartAction::Retire => {
                        pending_samples
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .stream_generation += 1;
                        let previous = stream.take();
                        // The Mac backend can retain a selected stream through its
                        // disconnect listener. Stop that unit before dropping it.
                        let stopped = !cfg!(target_os = "macos")
                            || previous.as_ref().is_none_or(|input| input.pause().is_ok());
                        drop(previous);
                        stopped
                    }
                    AudioRestartAction::Reopen => {
                        *stream = build().ok().filter(|input| input.play().is_ok());
                        stream.is_some()
                    }
                },
            );
        }
    };
    let (capture_error, microphone_lost) = {
        let mut written_samples = 0_u64;
        let mut leading_silence_written = false;
        let mut drain_buffer = Vec::new();
        let mut drain_gaps = Vec::new();
        let mut drain_pending = || -> Result<bool> {
            let overflowed = {
                let mut pending = pending_samples
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                std::mem::swap(&mut drain_buffer, &mut pending.samples);
                std::mem::swap(&mut drain_gaps, &mut pending.gaps);
                std::mem::take(&mut pending.overflowed)
            };
            if overflowed {
                return Err(RecordError::new(
                    error_codes::CAPTURE,
                    "capture microphone audio",
                    "microphone audio could not be written to disk fast enough",
                ));
            }
            if !leading_silence_written && !drain_buffer.is_empty() {
                let first_offset_ms = first_packet_offset_ms.load(Ordering::Relaxed);
                if pads_first_packet_offset(wav_layout, first_offset_ms) {
                    let wanted = crate::mic_timing::leading_silence_samples(
                        first_offset_ms,
                        sample_rate,
                        channels,
                    );
                    let silence = wanted.min(sample_capacity.saturating_sub(written_samples));
                    for _ in 0..silence {
                        writer.write_sample(0_i16).map_err(|e| {
                            RecordError::new(
                                error_codes::IO,
                                "pad microphone audio to capture clock",
                                e.to_string(),
                            )
                        })?;
                    }
                    written_samples = written_samples.saturating_add(silence);
                }
                leading_silence_written = true;
            }
            written_samples += super::wav::write_pending_pcm(
                &mut writer,
                &drain_buffer,
                &drain_gaps,
                sample_capacity.saturating_sub(written_samples),
            )
            .map_err(|e| {
                RecordError::new(error_codes::IO, "write microphone audio", e.to_string())
            })?;
            drain_gaps.clear();
            drain_buffer.clear();
            Ok(written_samples >= sample_capacity)
        };

        let started = std::time::Instant::now();
        let mut capture_error = None;
        let mut microphone_lost = false;
        while !stop.load(Ordering::Relaxed) {
            if let Some(ms) = max_ms {
                if started.elapsed() >= Duration::from_millis(ms) {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(40));
            let device_error = stream_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            restart_stream(&mut stream, device_error.is_some());
            if device_error.is_some() && !source.failed() {
                microphone_lost = true;
                break;
            }
            match drain_pending() {
                Ok(true) => {
                    // Classic WAV cannot represent another full frame. End the shared capture so
                    // video and audio stay aligned instead of silently truncating or corrupting audio.
                    if let Some(gate) = &pause_gate {
                        gate.closer()
                            .close_terminal_and_stop_at(stop, std::time::Instant::now());
                    } else {
                        stop.store(true, Ordering::Relaxed);
                    }
                    break;
                }
                Ok(false) => {}
                Err(error) => {
                    capture_error = Some(error);
                    break;
                }
            }
        }
        drop(stream); // stop capture

        if capture_error.is_none() {
            if microphone_lost || source.failed() {
                if let Err(error) = drain_pending() {
                    capture_error = Some(error);
                }
            } else if let Some(error) = stream_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                capture_error = Some(RecordError::new(
                    error_codes::CAPTURE,
                    "capture microphone audio",
                    error,
                ));
            } else if let Err(error) = drain_pending() {
                capture_error = Some(error);
            }
        }
        (capture_error, microphone_lost)
    };
    if let Some(error) = capture_error {
        drop(writer);
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    let samples_written = writer.len() > 0;
    if !should_publish_microphone(samples_written) {
        let _ = writer.finalize();
        discard_unpublished_staging(&temp_path);
        return Ok(MicStreamEnd {
            microphone_lost,
            samples_written: false,
            first_packet_offset_ms: None,
        });
    }
    if let Err(error) = writer.finalize() {
        let _ = std::fs::remove_file(&temp_path);
        return Err(RecordError::new(
            error_codes::IO,
            "finalize microphone audio",
            error.to_string(),
        ));
    }
    if let Err(error) = record_recovery::publish_new_synced(&temp_path, output_path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(RecordError::new(
            error_codes::IO,
            "publish microphone audio",
            error.to_string(),
        ));
    }
    Ok(MicStreamEnd {
        microphone_lost,
        samples_written,
        first_packet_offset_ms: (first_packet_offset_ms.load(Ordering::Relaxed) != u64::MAX)
            .then(|| first_packet_offset_ms.load(Ordering::Relaxed)),
    })
}
