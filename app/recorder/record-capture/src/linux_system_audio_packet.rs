//! Validate, clock and persist one PipeWire packet.

use super::{State, BITS_PER_SAMPLE, CHANNELS, SAMPLE_RATE};
use crate::system_wav::SystemWavWriter;
use pipewire::{self as pw, spa};
use std::fs::File;
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::time::{Duration, Instant};

pub(super) fn stage_wav(
    parent: &Path,
    indexed: bool,
) -> io::Result<(PathBuf, SystemWavWriter<BufWriter<File>>)> {
    SystemWavWriter::stage(
        parent,
        hound::WavSpec {
            channels: u16::try_from(CHANNELS).expect("fixed channel count fits u16"),
            sample_rate: SAMPLE_RATE,
            bits_per_sample: BITS_PER_SAMPLE,
            sample_format: hound::SampleFormat::Int,
        },
        indexed,
    )
}

pub(super) fn packet_samples(bytes: &[u8]) -> Option<usize> {
    packet_samples_count(bytes.len())
}

#[cfg(test)]
pub(super) fn record_packet(
    state: &mut State,
    bytes: &[u8],
    received_at: Duration,
) -> std::result::Result<(), String> {
    let now = Instant::now();
    record_packet_with_pause_gate(state, bytes, now - received_at, now, None, None, None)
}

pub(super) fn record_packet_with_pause_gate<W: Write + Seek>(
    state: &mut State<W>,
    bytes: &[u8],
    origin: Instant,
    received_at: Instant,
    pause_gate: Option<&crate::PauseGate>,
    captured_at: Option<Instant>,
    source: Option<&crate::pause_audio::AudioSource>,
) -> std::result::Result<(), String> {
    let packet =
        pause_gate.map(|gate| gate.begin_audio_packet(crate::RecordingStream::SystemAudio));
    let samples = packet_samples(bytes).ok_or_else(|| {
        "PipeWire delivered a nonempty system-audio buffer with an invalid S16LE frame size"
            .to_string()
    })?;
    if let Some(level) = state.level.as_deref() {
        level.note_packet_received();
    }
    let channels = u16::try_from(CHANNELS).expect("fixed channel count fits u16");
    let rate = super::SAMPLE_RATE;
    let (sparse_frames, gap_frames, bytes, metered_at) =
        if let (Some(gate), Some(packet)) = (pause_gate, packet.as_ref()) {
            if let Some(source) = source {
                source.observe_capture_time(captured_at);
            }
            if packet.is_paused() {
                return Ok(());
            }
            let Some((captured, position)) = gate.timed_audio_packet(
                crate::RecordingStream::SystemAudio,
                received_at,
                captured_at,
                source,
                |opened, time| {
                    let position = state.timing.record_wall_packet(
                        origin,
                        opened,
                        time,
                        samples,
                        (rate, channels),
                    )?;
                    Some((time.instant(), position))
                },
            ) else {
                return Ok(());
            };
            (
                position.sparse_gap,
                position.gap,
                &bytes[position.skip * usize::from(channels) * 2..],
                captured + crate::pause_audio::WallAudioPacket::frame_duration(position.skip, rate),
            )
        } else {
            // Timestamp a real packet before decoding or disk I/O adds scheduling delay.
            state
                .timing
                .record_packet(samples, received_at.saturating_duration_since(origin))
                .map_err(|error| error.to_string())?;
            (0, 0, bytes, received_at)
        };
    if let Some(level) = state.level.as_deref() {
        level.observe_s16le_bytes_at(bytes, metered_at);
    }
    let writer = state
        .writer
        .as_mut()
        .ok_or_else(|| "system-audio WAV writer was unavailable".to_string())?;
    writer
        .set_origin(
            state
                .timing
                .first_packet_offset_ms()
                .expect("admitted packet"),
        )
        .and_then(|()| writer.write_gap(sparse_frames))
        .and_then(|()| writer.write_sparse_pcm(gap_frames, bytes))
        .map_err(|_| "The system sound could not be saved.".into())
}

pub(super) fn set_error(state: &mut State, error: impl Into<String>) {
    if state.error.is_none() {
        state.error = Some(error.into());
    }
}

// The safe binding returns buffer data but does not expose pw_buffer.time.
// Return the dequeued buffer on every path just as pipewire::Buffer does.
pub(super) struct AudioBuffer<'a> {
    stream: &'a pw::stream::Stream,
    raw: NonNull<pw::sys::pw_buffer>,
}

impl<'a> AudioBuffer<'a> {
    pub(super) fn dequeue(stream: &'a pw::stream::Stream) -> Option<Self> {
        let raw = NonNull::new(unsafe { stream.dequeue_raw_buffer() })?;
        Some(Self { stream, raw })
    }

    pub(super) fn data(&mut self) -> Option<&mut spa::buffer::Data> {
        let buffer = unsafe { self.raw.as_ref().buffer.as_ref()? };
        if buffer.n_datas == 0 {
            return None;
        }
        unsafe { buffer.datas.cast::<spa::buffer::Data>().as_mut() }
    }

    pub(super) fn clock(&self, has_cycle_time: bool) -> (Option<u64>, Option<u64>) {
        let raw = self.raw.as_ptr();
        let pts = unsafe {
            (*raw).buffer.as_ref().and_then(|buffer| {
                let header = spa::sys::spa_buffer_find_meta_data(
                    buffer,
                    spa::sys::SPA_META_Header,
                    std::mem::size_of::<spa::sys::spa_meta_header>(),
                )
                .cast::<spa::sys::spa_meta_header>()
                .as_ref()?;
                u64::try_from(header.pts).ok().filter(|&pts| pts != 0)
            })
        };
        // This trailing field was introduced in PipeWire 1.0.5.
        let cycle = has_cycle_time
            .then(|| unsafe { (*raw).time })
            .filter(|&time| time != 0);
        (pts, cycle)
    }
}

impl Drop for AudioBuffer<'_> {
    fn drop(&mut self) {
        unsafe { self.stream.queue_raw_buffer(self.raw.as_ptr()) };
    }
}

pub(super) fn has_capture_cycle_time() -> bool {
    let version = unsafe { std::ffi::CStr::from_ptr(pw::sys::pw_get_library_version()) };
    let Ok(version) = version.to_str() else {
        return false;
    };
    let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
    matches!(
        (parts.next().flatten(), parts.next().flatten(), parts.next().flatten()),
        (Some(major), Some(minor), Some(patch)) if (major, minor, patch) >= (1, 0, 5)
    )
}

pub(super) fn capture_time(
    stream: &pw::stream::Stream,
    (pts, cycle): (Option<u64>, Option<u64>),
    size: usize,
) -> Option<Instant> {
    let ns = match pts {
        Some(pts) => pts,
        None => {
            // A buffer's cycle stamp survives queuing. With no source PTS, use
            // only a matching graph cycle's delay and include one full packet.
            // A queued old cycle cannot borrow delay from the current cycle.
            let cycle = cycle?;
            let timing = stream.time().ok()?;
            if u64::try_from(timing.now()).ok()? != cycle {
                return None;
            }
            let rate = timing.rate();
            let delay =
                u128::from(timing.delay().unsigned_abs()) * u128::from(rate.num) * 1_000_000_000;
            let delay = delay.checked_div(u128::from(rate.denom))?;
            let frames = packet_samples_count(size)? / CHANNELS as usize;
            let period =
                crate::pause_audio::WallAudioPacket::frame_duration(frames, super::SAMPLE_RATE);
            cycle.checked_sub(u64::try_from(delay.checked_add(period.as_nanos())?).ok()?)?
        }
    };
    // PipeWire's graph clock and Linux Instant are both CLOCK_MONOTONIC.
    // Read Instant first to keep the mapping on the conservative side.
    let before = Instant::now();
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } != 0 {
        return None;
    }
    let now = u64::try_from(now.tv_sec)
        .ok()?
        .checked_mul(1_000_000_000)?
        .checked_add(u64::try_from(now.tv_nsec).ok()?)?;
    before.checked_sub(Duration::from_nanos(now.checked_sub(ns)?))
}

fn packet_samples_count(size: usize) -> Option<usize> {
    let sample_bytes = usize::from(BITS_PER_SAMPLE / 8);
    (size != 0 && size.is_multiple_of(sample_bytes * CHANNELS as usize))
        .then_some(size / sample_bytes)
}

pub(super) fn header_param() -> spa::pod::Object {
    use spa::pod::{Property, Value};
    use spa::utils::{Id, SpaTypes};
    spa::pod::Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: spa::param::ParamType::Meta.as_raw(),
        properties: vec![
            Property {
                key: spa::sys::SPA_PARAM_META_type,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Id(Id(spa::sys::SPA_META_Header)),
            },
            Property {
                key: spa::sys::SPA_PARAM_META_size,
                flags: spa::pod::PropertyFlags::empty(),
                value: Value::Int(std::mem::size_of::<spa::sys::spa_meta_header>() as i32),
            },
        ],
    }
}

pub(super) fn format_param() -> spa::pod::Object {
    use spa::param::audio::{AudioFormat, AudioInfoRaw};
    use spa::param::ParamType;
    use spa::utils::SpaTypes;
    let mut info = AudioInfoRaw::new();
    info.set_format(AudioFormat::S16LE);
    info.set_rate(super::SAMPLE_RATE);
    info.set_channels(CHANNELS);
    spa::pod::Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    }
}

pub(super) fn serialize_param(object: spa::pod::Object) -> Result<Vec<u8>, impl std::fmt::Display> {
    spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(object),
    )
    .map(|(bytes, _)| bytes.into_inner())
}
