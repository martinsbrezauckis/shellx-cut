use record_core::{error_codes, RecordError, Result};

// Leave room for the RIFF/WAVE headers before hound's u32 byte counter reaches its limit.
// The limit is frame-aligned so every published WAV remains valid for multichannel input.
pub(super) const WAV_HEADER_MARGIN_BYTES: u64 = 4_096;

#[derive(Default)]
pub(super) struct PendingMicSamples {
    pub(super) samples: Vec<i16>,
    pub(super) gaps: Vec<(usize, u64)>,
    pub(super) overflowed: bool,
    pub(super) stream_generation: u64,
    next_frame: u64,
    #[cfg(windows)]
    last_timed_run: Option<(u64, std::time::Instant)>,
    #[cfg(windows)]
    provisional_gap: Option<ProvisionalGap>,
}

#[cfg(windows)]
struct ProvisionalGap {
    frames: u64,
    held_once: bool,
}

pub(super) struct MicPacketTime<'a> {
    pub(super) origin: std::time::Instant,
    pub(super) captured_at: Option<std::time::Instant>,
    pub(super) received_at: std::time::Instant,
    pub(super) generation: u64,
    pub(super) source: Option<&'a crate::pause_audio::AudioSource>,
    pub(super) channels: u16,
    pub(super) rate: u32,
}

pub(super) fn append_captured_samples<S>(
    pending: &mut PendingMicSamples,
    samples: &[S],
    limit: usize,
    pause_gate: Option<&crate::PauseGate>,
    time: MicPacketTime<'_>,
    pcm: impl Fn(&S) -> i16,
    observe_level: impl FnOnce(&[S], std::time::Instant),
) -> bool {
    use crate::pause_audio::WallAudioPacket;
    if time.generation != pending.stream_generation {
        return false;
    }
    // Only the immediately following callback can confirm continuity.
    #[cfg(windows)]
    let previous_gap = pending.provisional_gap.take();
    let packet =
        pause_gate.map(|gate| gate.begin_audio_packet(crate::RecordingStream::MicrophoneAudio));
    let (samples, observed_at) = if let (Some(gate), Some(packet)) = (pause_gate, packet.as_ref()) {
        let channels = usize::from(time.channels);
        if samples.is_empty() || channels == 0 || !samples.len().is_multiple_of(channels) {
            return false;
        }
        if let Some(source) = time.source {
            source.observe_capture_time(time.captured_at);
        }
        if packet.is_paused() {
            return false;
        }
        let Some((captured, position)) = gate.timed_audio_packet(
            crate::RecordingStream::MicrophoneAudio,
            time.received_at,
            time.captured_at,
            time.source,
            |opened, packet_time| {
                #[cfg(windows)]
                let run = time.captured_at.map(|_| (time.generation, opened));
                #[cfg(windows)]
                let jitter_frames = if run.is_some() && run == pending.last_timed_run {
                    u64::from(time.rate) / 500
                } else {
                    0
                };
                #[cfg(not(windows))]
                let jitter_frames = 0;
                let frames = samples.len() / channels;
                let place = |next| {
                    WallAudioPacket::place_with_jitter(
                        time.origin,
                        opened,
                        packet_time,
                        frames,
                        time.rate,
                        next,
                        jitter_frames,
                    )
                };
                let position = place(pending.next_frame);
                #[cfg(windows)]
                let position = {
                    // CPAL exposes WASAPI capture QPC but no device frame
                    // position. A late stamp can invent a partial gap, then
                    // trim the next packet when QPC returns to the cursor.
                    // Undo only that pair within one uninterrupted run.
                    let contiguous = previous_gap
                        .filter(|_| {
                            jitter_frames != 0 && position.as_ref().is_none_or(|p| p.skip != 0)
                        })
                        .and_then(|gap| place(pending.next_frame - gap.frames))
                        .filter(|p| p.skip == 0 && p.gap == 0);
                    if contiguous.is_some() {
                        pending.gaps.pop();
                    }
                    let position = contiguous.or(position)?;
                    if jitter_frames != 0
                        && position.skip == 0
                        && position.gap != 0
                        && position.gap < frames as u64
                    {
                        pending.provisional_gap = Some(ProvisionalGap {
                            frames: position.gap,
                            held_once: false,
                        });
                    }
                    pending.last_timed_run = run;
                    position
                };
                #[cfg(not(windows))]
                let position = position?;
                Some((packet_time.instant(), position))
            },
        ) else {
            return false;
        };
        if position.gap != 0 {
            pending.gaps.push((
                pending.samples.len(),
                position.gap.saturating_mul(channels as u64),
            ));
        }
        pending.next_frame = position.end;
        (
            &samples[position.skip * channels..],
            captured + WallAudioPacket::frame_duration(position.skip, time.rate),
        )
    } else {
        (samples, std::time::Instant::now())
    };
    observe_level(samples, observed_at);
    pending.extend(samples.iter().map(pcm), samples.len(), limit);
    true
}

impl PendingMicSamples {
    pub(super) fn drain_into(
        &mut self,
        samples: &mut Vec<i16>,
        gaps: &mut Vec<(usize, u64)>,
        _final_drain: bool,
    ) -> bool {
        std::mem::swap(samples, &mut self.samples);
        std::mem::swap(gaps, &mut self.gaps);
        // Keep only the undecided packet across at most one writer wake.
        // Stop, device loss and timeout all preserve the original gap.
        #[cfg(windows)]
        if let Some(mut gap) = self
            .provisional_gap
            .take()
            .filter(|gap| !_final_drain && !gap.held_once)
        {
            if let Some((offset, silence)) = gaps.pop() {
                self.samples.extend(samples.drain(offset..));
                self.gaps.push((0, silence));
                gap.held_once = true;
                self.provisional_gap = Some(gap);
            }
        }
        std::mem::take(&mut self.overflowed)
    }

    pub(super) fn extend<I>(&mut self, samples: I, incoming_len: usize, limit: usize)
    where
        I: IntoIterator<Item = i16>,
    {
        let remaining = limit.saturating_sub(self.samples.len());
        if incoming_len > remaining {
            self.overflowed = true;
        }
        self.samples.extend(samples.into_iter().take(remaining));
    }
}

pub(super) fn write_pending_pcm<W: std::io::Write + std::io::Seek>(
    writer: &mut hound::WavWriter<W>,
    pcm: &[i16],
    gaps: &[(usize, u64)],
    capacity: u64,
) -> std::result::Result<u64, hound::Error> {
    let mut cursor = 0;
    let mut written = 0;
    for (end, gap) in gaps.iter().copied().chain(std::iter::once((pcm.len(), 0))) {
        let available = capacity.saturating_sub(written);
        let chunk = &pcm[cursor..end];
        let count = (chunk.len() as u64).saturating_add(gap).min(available);
        let samples = chunk.iter().copied().chain(std::iter::repeat(0_i16));
        for sample in samples.take(usize::try_from(count).unwrap_or(usize::MAX)) {
            writer.write_sample(sample)?;
        }
        written += count;
        cursor = end;
        if written == capacity {
            break;
        }
    }
    Ok(written)
}

pub(super) fn wav_i16_sample_capacity(channels: u16) -> Result<u64> {
    let frame_bytes = u64::from(channels).checked_mul(2).ok_or_else(|| {
        RecordError::new(
            error_codes::CAPTURE,
            "microphone format",
            "microphone frame size overflowed",
        )
    })?;
    if frame_bytes == 0 {
        return Err(RecordError::new(
            error_codes::CAPTURE,
            "microphone format",
            "microphone reported zero channels",
        ));
    }
    let data_bytes = (u64::from(u32::MAX) - WAV_HEADER_MARGIN_BYTES) / frame_bytes * frame_bytes;
    Ok(data_bytes / 2)
}

pub(super) fn should_publish_microphone(samples_written: bool) -> bool {
    samples_written
}

pub(super) fn discard_unpublished_staging(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
}
