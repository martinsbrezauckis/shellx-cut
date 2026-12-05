//! Private WAV index of omitted zero frames. Entries are in physical PCM order.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use super::{
    cut_samples, kept_frame_ranges, open_input_nofollow, read_samples, KeptSegment, WavHeader,
};
use crate::{ManifestError, PauseSpans, WavCutSummary, MAX_PAUSE_SPANS};

/// Optional recorder-clock origin for indexed system PCM. Zero means no
/// packet has set the clock yet, otherwise the value is milliseconds plus one.
pub const WAV_CLOCK_CHUNK: [u8; 4] = *b"sxtm";
pub const WAV_GAP_CHUNK: [u8; 4] = *b"sxcg";
pub const WAV_GAP_ENTRY_BYTES: u32 = 16;
pub const WAV_GAP_INDEX_BYTES: u32 = (MAX_PAUSE_SPANS as u32 + 1) * WAV_GAP_ENTRY_BYTES;

#[derive(Clone, Copy, Debug)]
pub(super) struct Gap {
    start: u64,
    end: u64,
    omitted: u64,
}

pub(super) fn read_index(
    reader: &mut impl Read,
    size: u64,
    physical_frames: u64,
    frame_bytes: u64,
    strict: bool,
) -> Result<Vec<Gap>, ManifestError> {
    let invalid = || ManifestError::Invalid("Invalid recording sound gap index.".into());
    if size != u64::from(WAV_GAP_INDEX_BYTES) {
        return Err(invalid());
    }
    let mut gaps = Vec::new();
    let mut omitted = 0_u64;
    let mut previous_at = 0;
    let mut ended = false;
    let mut index = vec![0; WAV_GAP_INDEX_BYTES as usize];
    reader
        .read_exact(&mut index)
        .map_err(|error| super::io(Path::new("wav-input"), error))?;
    for entry in index.as_chunks::<{ WAV_GAP_ENTRY_BYTES as usize }>().0 {
        let physical_at = u64::from_le_bytes(entry[..8].try_into().unwrap());
        let frames = u64::from_le_bytes(entry[8..].try_into().unwrap());
        if frames == 0 {
            if !strict {
                break;
            }
            if physical_at != 0 {
                return Err(invalid());
            }
            ended = true;
            continue;
        }
        // Ordinary projection can discard a final gap written before its PCM.
        // Interrupted admission requires a complete index for the saved prefix.
        if !strict && physical_at == physical_frames {
            break;
        }
        if ended || physical_at >= physical_frames || physical_at < previous_at {
            return Err(invalid());
        }
        let start = physical_at
            .checked_mul(frame_bytes)
            .and_then(|at| at.checked_add(omitted))
            .ok_or_else(invalid)?;
        let bytes = frames.checked_mul(frame_bytes).ok_or_else(invalid)?;
        let end = start.checked_add(bytes).ok_or_else(invalid)?;
        omitted += bytes;
        gaps.push(Gap {
            start,
            end,
            omitted,
        });
        previous_at = physical_at;
    }
    Ok(gaps)
}

/// An indexed WAV with a verified header and gap index, including a native
/// staging WAV whose final RIFF sizes have yet to be published.
pub struct IndexedWav {
    header: WavHeader,
    samples: Samples<File>,
    frames: u64,
}

impl IndexedWav {
    pub fn open(path: &Path) -> Result<Self, ManifestError> {
        let (header, samples) = read_samples(open_input_nofollow(path)?, true)?;
        if header.gap_index.is_none() || header.data_size == 0 {
            return Err(ManifestError::Invalid(
                "Recording sound has no indexed PCM.".into(),
            ));
        }
        let frames = samples.wall_bytes(header.data_size)? / u64::from(header.block_align);
        Ok(Self {
            header,
            samples,
            frames,
        })
    }

    pub fn origin_ms(&self) -> Option<u64> {
        self.header.origin_ms
    }

    /// The older PipeWire layout stored only relative PCM positions.
    pub fn legacy_pipewire_duration_ms(&self) -> Option<u64> {
        (self.header.channels == 2
            && self.header.sample_rate == 48_000
            && self.samples.gaps.is_empty())
        .then(|| (self.frames * 1000).div_ceil(48_000))
    }

    pub fn validate_cut(&self, pauses: &PauseSpans) -> Result<(), ManifestError> {
        let (kept, _) = kept_frame_ranges(self.frames, self.header.sample_rate, pauses);
        let frame_bytes = u64::from(self.header.block_align);
        let silence = validate_projection(
            &self.samples.gaps,
            &kept,
            frame_bytes,
            self.header.data_size,
        )?;
        let pcm_bytes = kept
            .iter()
            .map(|segment| segment.in_frames * frame_bytes)
            .sum::<u64>();
        let output_bytes = pcm_bytes
            + kept
                .iter()
                .map(|segment| segment.pad_last_frame * frame_bytes)
                .sum::<u64>();
        if pcm_bytes <= silence || output_bytes > u64::from(u32::MAX - 36) {
            return Err(ManifestError::Invalid(
                "The saved system sound cannot be cut to the pause.".into(),
            ));
        }
        Ok(())
    }

    pub fn cut(
        self,
        writer: impl Write,
        pauses: &PauseSpans,
    ) -> Result<WavCutSummary, ManifestError> {
        cut_samples(self.header, self.samples, writer, pauses)
    }
}

/// A received index may account for omitted Pause time. It can only expand
/// the retained sound by the physical PCM size plus a small allowance for
/// active leading silence and the rounded edges around Pause.
pub(super) fn validate_projection(
    gaps: &[Gap],
    kept: &[KeptSegment],
    frame_bytes: u64,
    physical_bytes: u64,
) -> Result<u64, ManifestError> {
    const RETAINED_SILENCE_ALLOWANCE: u64 = 4 * 1024 * 1024;
    let limit = physical_bytes + RETAINED_SILENCE_ALLOWANCE;
    let mut budget = limit;
    for segment in kept {
        let start = segment.in_start * frame_bytes;
        let end = start + segment.in_frames * frame_bytes;
        let first = gaps.partition_point(|gap| gap.end <= start);
        for gap in gaps[first..].iter().take_while(|gap| gap.start < end) {
            let retained = end.min(gap.end) - start.max(gap.start);
            budget = budget.checked_sub(retained).ok_or_else(|| {
                ManifestError::Invalid(
                    "The recording sound gap exceeds the saved audio limit.".into(),
                )
            })?;
        }
    }
    Ok(limit - budget)
}

pub(super) struct Samples<R> {
    pub(super) input: R,
    pub(super) data_offset: u64,
    pub(super) position: u64,
    pub(super) gaps: Vec<Gap>,
}

impl<R> Samples<R> {
    pub(super) fn wall_bytes(&self, physical_bytes: u64) -> Result<u64, ManifestError> {
        physical_bytes
            .checked_add(self.gaps.last().map_or(0, |gap| gap.omitted))
            .ok_or_else(|| ManifestError::Invalid("Recording sound length overflowed.".into()))
    }
}

impl<R: Read + Seek> Read for Samples<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let next = self.gaps.partition_point(|gap| gap.end <= self.position);
        let omitted = next.checked_sub(1).map_or(0, |i| self.gaps[i].omitted);
        let available = if let Some(gap) = self.gaps.get(next) {
            if gap.start <= self.position {
                let count = (gap.end - self.position).min(output.len() as u64) as usize;
                output[..count].fill(0);
                self.position += count as u64;
                return Ok(count);
            }
            gap.start - self.position
        } else {
            u64::MAX
        };
        self.input.seek(SeekFrom::Start(
            self.data_offset + (self.position - omitted),
        ))?;
        let count = available.min(output.len() as u64) as usize;
        let read = self.input.read(&mut output[..count])?;
        self.position += read as u64;
        Ok(read)
    }
}
