//! CPAL callback construction for microphone capture and live meter updates.

use super::audio_level::RollingAudioLevel;
use super::device::MicRecordingGate;
#[cfg(target_os = "linux")]
use super::stream_callback::FirstPacketTiming;
use super::stream_callback::{capture_origin, mark_first_packet, record_peak};
use super::wav::{append_captured_samples, MicPacketTime, PendingMicSamples};
use cpal::traits::DeviceTrait;
use cpal::SampleFormat;
use record_core::{error_codes, RecordError, Result};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone)]
pub(super) struct MicCallbackControl {
    pub(super) ready: Arc<AtomicBool>,
    pub(super) capture_started: Instant,
    pub(super) meter_peak: Option<Arc<AtomicU32>>,
    pub(super) level: Option<Arc<RollingAudioLevel>>,
    pub(super) recording_gate: Option<Arc<MicRecordingGate>>,
    pub(super) pause_gate: Option<crate::PauseGate>,
}

#[derive(Clone)]
pub(super) struct MicCallbackBuffers {
    pub(super) pending_samples: Arc<Mutex<PendingMicSamples>>,
    pub(super) stream_error: Arc<Mutex<Option<String>>>,
    pub(super) first_packet_offset_ms: Arc<AtomicU64>,
    pub(super) source: Arc<crate::pause_audio::AudioSource>,
}

impl Default for MicCallbackBuffers {
    fn default() -> Self {
        Self {
            pending_samples: Default::default(),
            stream_error: Default::default(),
            first_packet_offset_ms: Arc::new(AtomicU64::new(u64::MAX)),
            source: Default::default(),
        }
    }
}

pub(super) fn build_input_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    format: SampleFormat,
    max_pending_samples: usize,
    control: MicCallbackControl,
    buffers: MicCallbackBuffers,
) -> Result<cpal::Stream> {
    let level = &control.level;
    let generation = buffers
        .pending_samples
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .stream_generation;
    let error_level = level.clone();
    let err_fn = {
        let stream_error = buffers.stream_error.clone();
        let pending = buffers.pending_samples.clone();
        move |_error: cpal::StreamError| {
            let pending = pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if pending.stream_generation != generation {
                return;
            }
            if let Some(level) = error_level.as_deref() {
                level.mark_device_lost();
            }
            let mut slot = stream_error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if slot.is_none() {
                *slot = Some("The microphone stream ended.".into());
            }
        }
    };

    if let (Some(level), Some(gate)) = (level, &control.pause_gate) {
        level.bind_pause_gate(gate, crate::RecordingStream::MicrophoneAudio);
    }
    let input = CallbackInput {
        control,
        buffers,
        generation,
        limit: max_pending_samples,
        channels: config.channels,
        rate: config.sample_rate.0,
        clock: super::stream_callback::CaptureTimestamp::new(),
    };
    match format {
        SampleFormat::F32 => device.build_input_stream(
            config,
            input.callback(f32_pcm, RollingAudioLevel::observe_f32_at),
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            config,
            input.callback(i16_pcm, RollingAudioLevel::observe_i16_at),
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            config,
            input.callback(u16_pcm, RollingAudioLevel::observe_u16_at),
            err_fn,
            None,
        ),
        other => {
            return Err(RecordError::new(
                error_codes::CAPTURE,
                "audio format",
                format!("unsupported sample format {other:?}"),
            ));
        }
    }
    .map_err(|error| {
        RecordError::new(
            error_codes::CAPTURE,
            "build audio stream",
            error.to_string(),
        )
    })
}

struct CallbackInput {
    control: MicCallbackControl,
    buffers: MicCallbackBuffers,
    generation: u64,
    limit: usize,
    channels: u16,
    rate: u32,
    clock: super::stream_callback::CaptureTimestamp,
}

impl CallbackInput {
    fn callback<S: cpal::SizedSample + 'static>(
        self,
        pcm: fn(&S) -> i16,
        observe: fn(&RollingAudioLevel, &[S], Instant),
    ) -> impl FnMut(&[S], &cpal::InputCallbackInfo) + Send + 'static {
        let mut clock = self.clock;
        move |samples, info| {
            let delivered_at = Instant::now();
            let control = &self.control;
            let Some(origin) = capture_origin(
                &control.ready,
                control.recording_gate.as_ref(),
                control.capture_started,
            ) else {
                return;
            };
            let gate = control.pause_gate.as_ref();
            if gate.is_none() {
                #[cfg(target_os = "linux")]
                mark_first_packet(
                    &control.ready,
                    &self.buffers.first_packet_offset_ms,
                    origin,
                    FirstPacketTiming {
                        info,
                        samples: samples.len(),
                        channels: self.channels,
                        sample_rate: self.rate,
                        has_recording_gate: control.recording_gate.is_some(),
                    },
                );
                #[cfg(not(target_os = "linux"))]
                mark_first_packet(&control.ready, &self.buffers.first_packet_offset_ms, origin);
            }
            let mut pending = self
                .buffers
                .pending_samples
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let accepted = append_captured_samples(
                &mut pending,
                samples,
                self.limit,
                gate,
                MicPacketTime {
                    origin,
                    received_at: delivered_at,
                    generation: self.generation,
                    source: Some(&self.buffers.source),
                    captured_at: gate.and_then(|_| clock.capture_time(info, delivered_at)),
                    channels: self.channels,
                    rate: self.rate,
                },
                pcm,
                |samples, observed_at| {
                    if let Some(peak) = control.meter_peak.as_deref() {
                        for sample in samples {
                            record_peak(peak, pcm(sample));
                        }
                    }
                    if let Some(level) = control.level.as_deref() {
                        observe(level, samples, observed_at);
                    }
                },
            );
            if gate.is_some() && accepted {
                // Gated writes already place the first frame on the wall-time WAV.
                self.buffers
                    .first_packet_offset_ms
                    .store(0, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
}

pub(super) fn f32_pcm(sample: &f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * 32767.0) as i16
}

pub(super) fn i16_pcm(sample: &i16) -> i16 {
    *sample
}

pub(super) fn u16_pcm(sample: &u16) -> i16 {
    (i32::from(*sample) - 32768) as i16
}
