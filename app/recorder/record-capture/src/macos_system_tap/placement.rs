//! Core Audio wall-frame placement and the gap index shared with its WAV copies.

use crate::macos_system_audio_spool::TapGaps;
use crate::pause_audio::AudioSource;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct TapPlacement {
    gaps: TapGaps,
    omitted_frames: u64,
}

pub(super) struct TapGate {
    pub(super) gate: crate::PauseGate,
    pub(super) source: Arc<AudioSource>,
    origin: Instant,
    placement: Mutex<TapPlacement>,
}

impl TapGate {
    pub(super) fn new(gate: crate::PauseGate, origin: Instant, source: Arc<AudioSource>) -> Self {
        Self {
            gate,
            source,
            origin,
            placement: Mutex::default(),
        }
    }

    pub(super) fn take_gaps(&self) -> TapGaps {
        let mut placement = self
            .placement
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut placement.gaps)
    }

    pub(super) fn copy_gaps(&self, first: u64, end: u64) -> TapGaps {
        let placement = self
            .placement
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let gaps = &placement.gaps;
        let start_index = gaps.entries.partition_point(|&(frame, _)| frame < first);
        let end_index = gaps.entries.partition_point(|&(frame, _)| frame < end);
        TapGaps {
            sparse_leading: gaps.sparse_leading,
            entries: gaps.entries[start_index..end_index]
                .iter()
                .map(|&(at, frames)| (at - first, frames))
                .collect(),
        }
    }

    pub(super) fn place_packet(
        &self,
        received_at: Instant,
        captured_at: Option<Instant>,
        frames: usize,
        rate: u32,
        next_frame: u64,
        first_offset_ms: &mut u64,
    ) -> Option<(usize, usize)> {
        use crate::pause_audio::WallAudioPacket;
        self.gate.timed_audio_packet_with_resume(
            crate::RecordingStream::SystemAudio,
            received_at,
            captured_at,
            Some(&self.source),
            |opened, time, resumed| {
                let first = *first_offset_ms == u64::MAX;
                let offset = if first {
                    WallAudioPacket::offset_ms(self.origin, opened, time.instant())
                } else {
                    *first_offset_ms
                };
                let origin = self.origin.checked_add(Duration::from_millis(offset))?;
                let mut placement = self.placement.lock().ok()?;
                let next = next_frame.checked_add(placement.omitted_frames)?;
                let mut position =
                    WallAudioPacket::place(origin, opened, time, frames, rate, next)?;
                position.sparsify_before_open(origin, opened, rate, next);
                let silence = usize::try_from(position.gap).ok()?;
                if position.sparse_gap != 0 {
                    placement.omitted_frames += position.sparse_gap;
                    placement
                        .gaps
                        .entries
                        .push((next_frame, position.sparse_gap));
                }
                if first {
                    placement.gaps.sparse_leading = resumed;
                }
                *first_offset_ms = offset;
                Some((position.skip, silence))
            },
        )
    }
}
