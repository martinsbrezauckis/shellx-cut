//! Pure streaming sample-exact cut of pause spans from 16-bit PCM WAV files.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::manifest::{io, is_plain_dir, is_plain_regular_file};
use crate::staging::create_staging_file;
use crate::{ManifestError, PauseSpans};

mod gaps;
pub use gaps::{
    IndexedWav, WAV_CLOCK_CHUNK, WAV_GAP_CHUNK, WAV_GAP_ENTRY_BYTES, WAV_GAP_INDEX_BYTES,
};

const MAX_WAV_CHUNKS: usize = 1_024;
const STREAM_BUF_BYTES: usize = 64 * 1024;

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WavCutFault {
    SyncStage,
    Publish,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeptSegment {
    in_start: u64,
    in_frames: u64,
    pad_last_frame: u64,
}

/// Summary of a completed WAV pause cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WavCutSummary {
    pub sample_rate: u32,
    pub channels: u16,
    pub input_frames: u64,
    pub output_frames: u64,
    pub removed_frames: u64,
    /// `true` when at least one pause boundary fell past the end of the WAV
    /// file and was clamped to the available sample frames.
    pub clamped_past_end: bool,
}

#[derive(Debug, Clone, Copy)]
struct WavHeader {
    channels: u16,
    sample_rate: u32,
    block_align: u16,
    data_offset: u64,
    data_size: u64,
    gap_index: Option<(u64, u64)>,
    origin_ms: Option<u64>,
}

/// Inspect physical PCM only. Omitted gaps are silent, and the index and other
/// metadata must never count as audio. Read every sample of short recordings
/// and at most 64 evenly spaced 64 KiB windows (including both ends) otherwise.
pub fn wav_signal_detected(path: &Path, minimum_peak: u16) -> Result<bool, ManifestError> {
    let mut file = open_input_nofollow(path)?;
    let header = parse_wav_header(&mut file, false)?;
    let mut buffer = vec![0; STREAM_BUF_BYTES];
    let size = header.data_size.min(STREAM_BUF_BYTES as u64);
    let count = header.data_size.div_ceil(STREAM_BUF_BYTES as u64).min(64);
    for window in 0..count {
        let start = (header.data_size - size) * window / (count - 1).max(1);
        let chunk = &mut buffer[..size as usize];
        file.seek(SeekFrom::Start(header.data_offset + start / 2 * 2))
            .and_then(|_| file.read_exact(chunk))
            .map_err(|source| io(path, source))?;
        if chunk
            .as_chunks::<2>()
            .0
            .iter()
            .any(|&pair| i16::from_le_bytes(pair).unsigned_abs() >= minimum_peak)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Remove `pauses` from a 16-bit PCM WAV stream using bounded memory and write
/// a valid RIFF/WAVE output with updated header sizes.
pub fn cut_wav_stream<R: Read + Seek, W: Write>(
    reader: R,
    writer: W,
    pauses: &PauseSpans,
) -> Result<WavCutSummary, ManifestError> {
    let (header, samples) = read_samples(reader, false)?;
    cut_samples(header, samples, writer, pauses)
}

fn read_samples<R: Read + Seek>(
    mut reader: R,
    indexed_part: bool,
) -> Result<(WavHeader, gaps::Samples<R>), ManifestError> {
    let header = parse_wav_header(&mut reader, indexed_part)?;
    let frame_bytes = u64::from(header.block_align);
    let gaps = if let Some((offset, size)) = header.gap_index {
        reader
            .seek(SeekFrom::Start(offset))
            .map_err(|source| io(Path::new("wav-input"), source))?;
        gaps::read_index(
            &mut reader,
            size,
            header.data_size / frame_bytes,
            frame_bytes,
            indexed_part,
        )?
    } else {
        Vec::new()
    };
    let samples = gaps::Samples {
        input: reader,
        data_offset: header.data_offset,
        position: 0,
        gaps,
    };
    Ok((header, samples))
}

fn cut_samples<R: Read + Seek, W: Write>(
    header: WavHeader,
    mut samples: gaps::Samples<R>,
    mut writer: W,
    pauses: &PauseSpans,
) -> Result<WavCutSummary, ManifestError> {
    let frame_bytes = u64::from(header.block_align);
    let input_frames = samples.wall_bytes(header.data_size)? / frame_bytes;
    let (kept_ranges, clamped_past_end) =
        kept_frame_ranges(input_frames, header.sample_rate, pauses);
    if !samples.gaps.is_empty() {
        gaps::validate_projection(&samples.gaps, &kept_ranges, frame_bytes, header.data_size)?;
    }

    let mut output_frames = 0u64;
    for seg in &kept_ranges {
        output_frames = output_frames
            .checked_add(seg.in_frames)
            .and_then(|sum| sum.checked_add(seg.pad_last_frame))
            .ok_or_else(|| ManifestError::Invalid("WAV output frame count overflowed".into()))?;
    }
    let out_data_bytes = output_frames
        .checked_mul(frame_bytes)
        .filter(|&bytes| bytes <= u64::from(u32::MAX - 36))
        .map(|bytes| bytes as u32)
        .ok_or_else(|| ManifestError::Invalid("WAV output exceeds 4 GiB RIFF limit".into()))?;
    let riff_size = out_data_bytes + 36;
    let byte_rate = header
        .sample_rate
        .checked_mul(u32::from(header.block_align))
        .ok_or_else(|| ManifestError::Invalid("WAV byte rate overflowed".into()))?;

    write_pcm16_header(
        &mut writer,
        riff_size,
        header.channels,
        header.sample_rate,
        byte_rate,
        header.block_align,
        out_data_bytes,
    )?;

    let frame_usize = usize::from(header.block_align);
    let buf_capacity = (STREAM_BUF_BYTES.max(frame_usize) / frame_usize) * frame_usize;
    let mut buffer = vec![0u8; buf_capacity];
    let mut last_frame = vec![0u8; frame_usize];
    for seg in &kept_ranges {
        samples.position = seg.in_start * frame_bytes;
        let mut remaining = seg.in_frames.saturating_mul(frame_bytes);
        while remaining > 0 {
            let chunk = remaining.min(buffer.len() as u64) as usize;
            samples.read_exact(&mut buffer[..chunk]).map_err(|source| {
                if source.kind() == std::io::ErrorKind::UnexpectedEof {
                    ManifestError::Invalid("truncated WAV audio data".into())
                } else {
                    io(Path::new("wav-input"), source)
                }
            })?;
            writer
                .write_all(&buffer[..chunk])
                .map_err(|source| io(Path::new("wav-output"), source))?;
            if seg.pad_last_frame > 0 && chunk >= frame_usize {
                last_frame.copy_from_slice(&buffer[chunk - frame_usize..chunk]);
            }
            remaining -= chunk as u64;
        }
        for _ in 0..seg.pad_last_frame {
            writer
                .write_all(&last_frame)
                .map_err(|source| io(Path::new("wav-output"), source))?;
        }
    }
    writer
        .flush()
        .map_err(|source| io(Path::new("wav-output"), source))?;

    Ok(WavCutSummary {
        sample_rate: header.sample_rate,
        channels: header.channels,
        input_frames,
        output_frames,
        removed_frames: input_frames.saturating_sub(output_frames),
        clamped_past_end,
    })
}

/// Remove `pauses` from `input` (a local plain 16-bit PCM WAV file) and atomically
/// write the result to `output` (safe when `output` is a new path or replaces
/// an existing plain regular file).
pub fn cut_wav_file(
    input: &Path,
    output: &Path,
    pauses: &PauseSpans,
) -> Result<WavCutSummary, ManifestError> {
    cut_wav_file_impl(
        input,
        output,
        pauses,
        #[cfg(test)]
        None,
    )
}

pub(crate) fn cut_wav_file_impl(
    input: &Path,
    output: &Path,
    pauses: &PauseSpans,
    #[cfg(test)] fault: Option<WavCutFault>,
) -> Result<WavCutSummary, ManifestError> {
    if !is_plain_regular_file(input)? {
        return Err(ManifestError::Invalid(
            "input WAV is missing, a link, or not an ordinary file".into(),
        ));
    }
    let out_dir = output
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !is_plain_dir(out_dir)? {
        return Err(ManifestError::Invalid(
            "WAV output parent is not a local directory".into(),
        ));
    }
    let replace_existing = match fs::symlink_metadata(output) {
        Ok(_) => {
            if !is_plain_regular_file(output)? {
                return Err(ManifestError::Invalid(
                    "WAV output path is a link or not an ordinary file".into(),
                ));
            }
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(source) => return Err(io(output, source)),
    };

    let source = open_input_nofollow(input)?;
    let (staging_path, mut stage_file) =
        create_staging_file(out_dir, "wav-cut").map_err(|source| io(out_dir, source))?;
    let write_result = (|| -> Result<WavCutSummary, ManifestError> {
        let summary = cut_wav_stream(source, &mut stage_file, pauses)?;
        #[cfg(test)]
        if matches!(fault, Some(WavCutFault::SyncStage)) {
            return Err(io(
                &staging_path,
                std::io::Error::other("injected WAV staging sync failure"),
            ));
        }
        stage_file
            .sync_all()
            .map_err(|source| io(&staging_path, source))?;
        Ok(summary)
    })();
    drop(stage_file);
    let summary = match write_result {
        Ok(summary) => summary,
        Err(error) => {
            let _ = fs::remove_file(&staging_path);
            return Err(error);
        }
    };

    let publish_result = {
        #[cfg(test)]
        if matches!(fault, Some(WavCutFault::Publish)) {
            Err(std::io::Error::other("injected WAV publish failure"))
        } else if replace_existing {
            crate::atomic::replace_file_synced(&staging_path, output)
        } else {
            crate::atomic::publish_new_synced(&staging_path, output)
        }
        #[cfg(not(test))]
        if replace_existing {
            crate::atomic::replace_file_synced(&staging_path, output)
        } else {
            crate::atomic::publish_new_synced(&staging_path, output)
        }
    };
    if let Err(source) = publish_result {
        let _ = fs::remove_file(&staging_path);
        return Err(io(output, source));
    }
    Ok(summary)
}

pub(crate) fn open_input_nofollow(path: &Path) -> Result<File, ManifestError> {
    crate::single_name::open_readonly_nofollow(path).map_err(|source| {
        if source.kind() == std::io::ErrorKind::InvalidInput {
            ManifestError::Invalid("input WAV is missing, a link, or not an ordinary file".into())
        } else {
            io(path, source)
        }
    })
}

fn valid_trailing_fourcc(id: &[u8; 4]) -> bool {
    id.iter().all(|byte| (0x20..=0x7E).contains(byte)) && id != b"RIFF" && id != b"data"
}

fn validate_trailing_chunks<R: Read + Seek>(
    reader: &mut R,
    mut pos: u64,
    file_len: u64,
    chunks_used: usize,
) -> Result<(), ManifestError> {
    let mut chunks = chunks_used;
    while pos < file_len {
        if chunks >= MAX_WAV_CHUNKS {
            return Err(ManifestError::Invalid(
                "WAV trailing chunks exceeded maximum chunk count".into(),
            ));
        }
        if pos + 8 > file_len {
            return Err(ManifestError::Invalid(
                "unfinished or corrupt WAV: trailing bytes after data are not valid RIFF chunks"
                    .into(),
            ));
        }
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|source| io(Path::new("wav-input"), source))?;
        let mut chunk = [0u8; 8];
        reader
            .read_exact(&mut chunk)
            .map_err(|_| ManifestError::Invalid("truncated WAV trailing chunk header".into()))?;
        let id: [u8; 4] = [chunk[0], chunk[1], chunk[2], chunk[3]];
        if !valid_trailing_fourcc(&id) {
            return Err(ManifestError::Invalid(
                "unfinished or corrupt WAV: trailing bytes after data are not valid RIFF chunks"
                    .into(),
            ));
        }
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        let padded = size.checked_add(size & 1).ok_or_else(|| {
            ManifestError::Invalid("WAV trailing chunk padding overflowed".into())
        })?;
        let next_pos = pos
            .checked_add(8)
            .and_then(|start| start.checked_add(padded))
            .ok_or_else(|| ManifestError::Invalid("WAV trailing chunk offset overflowed".into()))?;
        if next_pos > file_len {
            return Err(ManifestError::Invalid(
                "unfinished or corrupt WAV: trailing bytes after data extend past end of file"
                    .into(),
            ));
        }
        pos = next_pos;
        chunks += 1;
    }
    Ok(())
}

fn parse_wav_header<R: Read + Seek>(
    reader: &mut R,
    indexed_part: bool,
) -> Result<WavHeader, ManifestError> {
    let file_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|source| io(Path::new("wav-input"), source))?;
    if file_len < 12 {
        return Err(ManifestError::Invalid("truncated WAV header".into()));
    }
    if file_len > u64::from(u32::MAX) + 8 {
        return Err(ManifestError::Invalid(
            "input WAV exceeds 4 GiB RIFF limit".into(),
        ));
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|source| io(Path::new("wav-input"), source))?;
    let mut riff = [0u8; 12];
    reader.read_exact(&mut riff).map_err(|source| {
        if source.kind() == std::io::ErrorKind::UnexpectedEof {
            ManifestError::Invalid("truncated WAV header".into())
        } else {
            io(Path::new("wav-input"), source)
        }
    })?;
    if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return Err(ManifestError::Invalid(
            "input is not a RIFF/WAVE file".into(),
        ));
    }
    let riff_size = u64::from(u32::from_le_bytes([riff[4], riff[5], riff[6], riff[7]]));
    let riff_end = 8u64
        .checked_add(riff_size)
        .ok_or_else(|| ManifestError::Invalid("WAV RIFF size overflowed".into()))?;

    let mut pos = 12u64;
    let mut fmt: Option<(u16, u32, u16)> = None;
    let mut gap_index = None;
    let mut origin = None;
    for chunk_index in 0..MAX_WAV_CHUNKS {
        if pos + 8 > file_len {
            return Err(ManifestError::Invalid(
                "truncated WAV chunk header before data".into(),
            ));
        }
        reader
            .seek(SeekFrom::Start(pos))
            .map_err(|source| io(Path::new("wav-input"), source))?;
        let mut chunk = [0u8; 8];
        reader
            .read_exact(&mut chunk)
            .map_err(|_| ManifestError::Invalid("truncated WAV chunk header".into()))?;
        let id = &chunk[0..4];
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        let payload_start = pos + 8;
        let payload_end = payload_start
            .checked_add(size)
            .ok_or_else(|| ManifestError::Invalid("WAV chunk size overflowed".into()))?;

        if id == b"fmt " {
            if size < 16 || payload_end > file_len {
                return Err(ManifestError::Invalid("truncated WAV fmt chunk".into()));
            }
            let mut fmt_bytes = [0u8; 16];
            reader
                .read_exact(&mut fmt_bytes)
                .map_err(|_| ManifestError::Invalid("truncated WAV fmt chunk".into()))?;
            let audio_format = u16::from_le_bytes([fmt_bytes[0], fmt_bytes[1]]);
            let channels = u16::from_le_bytes([fmt_bytes[2], fmt_bytes[3]]);
            let sample_rate =
                u32::from_le_bytes([fmt_bytes[4], fmt_bytes[5], fmt_bytes[6], fmt_bytes[7]]);
            let block_align = u16::from_le_bytes([fmt_bytes[12], fmt_bytes[13]]);
            let bits_per_sample = u16::from_le_bytes([fmt_bytes[14], fmt_bytes[15]]);
            if audio_format != 1 || bits_per_sample != 16 {
                return Err(ManifestError::Invalid(format!(
                    "unsupported WAV format (format={audio_format}, bits={bits_per_sample}; expected 16-bit PCM)"
                )));
            }
            if channels == 0 || sample_rate == 0 || Some(block_align) != channels.checked_mul(2) {
                return Err(ManifestError::Invalid(format!(
                    "invalid WAV PCM geometry (channels={channels}, sample_rate={sample_rate}, block_align={block_align})"
                )));
            }
            fmt = Some((channels, sample_rate, block_align));
        } else if id == WAV_GAP_CHUNK {
            if gap_index.is_some() || payload_end > file_len {
                return Err(ManifestError::Invalid(
                    "Invalid recording sound gap index.".into(),
                ));
            }
            gap_index = Some((payload_start, size));
        } else if id == WAV_CLOCK_CHUNK && indexed_part {
            if origin.is_some() || size != 8 || payload_end > file_len {
                return Err(ManifestError::Invalid(
                    "Invalid recording sound clock.".into(),
                ));
            }
            let mut clock = [0; 8];
            reader
                .read_exact(&mut clock)
                .map_err(|source| io(Path::new("wav-input"), source))?;
            origin = Some(u64::from_le_bytes(clock));
        } else if id == b"data" {
            let Some((channels, sample_rate, block_align)) = fmt else {
                return Err(ManifestError::Invalid(
                    "WAV data chunk appeared before fmt chunk".into(),
                ));
            };
            let (size, riff_end, payload_end) =
                if indexed_part && gap_index.is_some() && size == 0 && riff_end == payload_start {
                    // The native writer leaves the original empty RIFF header
                    // until Stop. Only complete physically present PCM counts.
                    (file_len - payload_start, file_len, file_len)
                } else {
                    (size, riff_end, payload_end)
                };
            if payload_end > file_len {
                return Err(ManifestError::Invalid(format!(
                    "truncated WAV audio data: expected {size} bytes, found {} bytes",
                    file_len.saturating_sub(payload_start)
                )));
            }
            if size % u64::from(block_align) != 0 {
                return Err(ManifestError::Invalid(
                    "truncated WAV sample frame: data chunk is not frame-aligned".into(),
                ));
            }
            if riff_end != file_len {
                if size == 0 && file_len > payload_start {
                    return Err(ManifestError::Invalid(
                        "unfinished WAV: data size is 0 with audio bytes after it; repair the recording copy first"
                            .into(),
                    ));
                }
                return Err(ManifestError::Invalid(format!(
                    "unfinished or inconsistent WAV: RIFF size covers {riff_end} bytes, file is {file_len} bytes; repair the recording copy first"
                )));
            }
            let data_padded = size
                .checked_add(size & 1)
                .ok_or_else(|| ManifestError::Invalid("WAV data padding overflowed".into()))?;
            let after_data = payload_start
                .checked_add(data_padded)
                .ok_or_else(|| ManifestError::Invalid("WAV data end overflowed".into()))?;
            if after_data > file_len {
                return Err(ManifestError::Invalid(
                    "truncated WAV data chunk padding".into(),
                ));
            }
            validate_trailing_chunks(reader, after_data, file_len, chunk_index + 1)?;
            return Ok(WavHeader {
                channels,
                sample_rate,
                block_align,
                data_offset: payload_start,
                data_size: size,
                gap_index,
                origin_ms: match origin {
                    Some(0) if indexed_part => {
                        return Err(ManifestError::Invalid(
                            "Recording sound clock was not saved.".into(),
                        ));
                    }
                    Some(value) => Some(value - 1),
                    None => None,
                },
            });
        }

        let padded = size
            .checked_add(size & 1)
            .ok_or_else(|| ManifestError::Invalid("WAV chunk padding overflowed".into()))?;
        pos = payload_start
            .checked_add(padded)
            .ok_or_else(|| ManifestError::Invalid("WAV chunk offset overflowed".into()))?;
    }
    Err(ManifestError::Invalid(
        "WAV header exceeded maximum chunk count without finding data".into(),
    ))
}

fn frame_at_ms(ms: u64, sample_rate: u32) -> u64 {
    let frames = (u128::from(ms) * u128::from(sample_rate) + 500) / 1_000;
    u64::try_from(frames).unwrap_or(u64::MAX)
}

fn kept_frame_ranges(
    input_frames: u64,
    sample_rate: u32,
    pauses: &PauseSpans,
) -> (Vec<KeptSegment>, bool) {
    let mut kept = Vec::with_capacity(pauses.spans().len() + 1);
    let mut in_cursor_frame = 0u64;
    let mut out_cursor_frames = 0u64;
    let mut clamped_past_end = false;
    let mut clamped_to_eof = false;

    for span in pauses.spans() {
        let raw_start = frame_at_ms(span.start_ms, sample_rate);
        let raw_end = frame_at_ms(span.end_ms, sample_rate);
        if raw_start > input_frames || raw_end > input_frames {
            clamped_past_end = true;
        }
        if !clamped_to_eof {
            if raw_start > input_frames {
                if input_frames > in_cursor_frame {
                    kept.push(KeptSegment {
                        in_start: in_cursor_frame,
                        in_frames: input_frames - in_cursor_frame,
                        pad_last_frame: 0,
                    });
                }
                in_cursor_frame = input_frames;
                clamped_to_eof = true;
            } else {
                let avail_frames = raw_start.saturating_sub(in_cursor_frame);
                let target_out_end = frame_at_ms(pauses.compact(span.start_ms), sample_rate);
                let target_frames = target_out_end.saturating_sub(out_cursor_frames);
                let copy_frames = avail_frames.min(target_frames);
                let pad_last_frame = if avail_frames > 0 {
                    target_frames.saturating_sub(copy_frames)
                } else {
                    0
                };
                if copy_frames > 0 || pad_last_frame > 0 {
                    kept.push(KeptSegment {
                        in_start: in_cursor_frame,
                        in_frames: copy_frames,
                        pad_last_frame,
                    });
                    out_cursor_frames += copy_frames + pad_last_frame;
                }
                in_cursor_frame = in_cursor_frame.max(raw_end.min(input_frames));
                if raw_end >= input_frames {
                    clamped_to_eof = true;
                }
            }
        }
    }

    if let Some(open) = pauses.open_start_ms() {
        let raw_open = frame_at_ms(open, sample_rate);
        if raw_open > input_frames {
            clamped_past_end = true;
        }
        if !clamped_to_eof {
            if raw_open > input_frames {
                if input_frames > in_cursor_frame {
                    kept.push(KeptSegment {
                        in_start: in_cursor_frame,
                        in_frames: input_frames - in_cursor_frame,
                        pad_last_frame: 0,
                    });
                }
            } else {
                let avail_frames = raw_open.saturating_sub(in_cursor_frame);
                let target_out_end = frame_at_ms(pauses.compact(open), sample_rate);
                let target_frames = target_out_end.saturating_sub(out_cursor_frames);
                let copy_frames = avail_frames.min(target_frames);
                let pad_last_frame = if avail_frames > 0 {
                    target_frames.saturating_sub(copy_frames)
                } else {
                    0
                };
                if copy_frames > 0 || pad_last_frame > 0 {
                    kept.push(KeptSegment {
                        in_start: in_cursor_frame,
                        in_frames: copy_frames,
                        pad_last_frame,
                    });
                }
            }
        }
    } else if !clamped_to_eof && in_cursor_frame < input_frames {
        kept.push(KeptSegment {
            in_start: in_cursor_frame,
            in_frames: input_frames - in_cursor_frame,
            pad_last_frame: 0,
        });
    }
    (kept, clamped_past_end)
}

fn write_pcm16_header<W: Write>(
    writer: &mut W,
    riff_size: u32,
    channels: u16,
    sample_rate: u32,
    byte_rate: u32,
    block_align: u16,
    data_size: u32,
) -> Result<(), ManifestError> {
    let mut header = [0u8; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&riff_size.to_le_bytes());
    header[8..12].copy_from_slice(b"WAVE");
    header[12..16].copy_from_slice(b"fmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&1u16.to_le_bytes());
    header[22..24].copy_from_slice(&channels.to_le_bytes());
    header[24..28].copy_from_slice(&sample_rate.to_le_bytes());
    header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    header[32..34].copy_from_slice(&block_align.to_le_bytes());
    header[34..36].copy_from_slice(&16u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&data_size.to_le_bytes());
    writer
        .write_all(&header)
        .map_err(|source| io(Path::new("wav-output"), source))
}
