//! Stream system sound to an ordinary PCM data chunk and index omitted silence.

use record_recovery::{WAV_CLOCK_CHUNK, WAV_GAP_CHUNK, WAV_GAP_ENTRY_BYTES, WAV_GAP_INDEX_BYTES};
use std::fs::File;
use std::io::{self, BufWriter, Cursor, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub(crate) struct SystemWavWriter<W> {
    file: W,
    channels: u16,
    data_start: u64,
    data_bytes: u32,
    gap_entry: u64,
    gap_end: u64,
    origin_position: Option<u64>,
}

impl SystemWavWriter<BufWriter<File>> {
    pub(crate) fn stage(
        parent: &Path,
        spec: hound::WavSpec,
        indexed: bool,
    ) -> io::Result<(PathBuf, Self)> {
        let (path, file) = record_recovery::create_staging_file(parent, "system-wav")?;
        match Self::new(BufWriter::new(file), spec, indexed) {
            Ok(writer) => Ok((path, writer)),
            Err(_) => {
                let _ = std::fs::remove_file(path);
                Err(io::Error::other(
                    "The system sound file could not be created.",
                ))
            }
        }
    }
}

impl<W: Write + Seek> SystemWavWriter<W> {
    pub(crate) fn new(
        mut file: W,
        spec: hound::WavSpec,
        indexed: bool,
    ) -> Result<Self, hound::Error> {
        let mut header = Cursor::new(Vec::new());
        hound::WavWriter::new(&mut header, spec)?.finalize()?;
        let header = header.into_inner();
        let data_header = header.len() - 8;
        file.write_all(&header[..data_header])?;
        let gap_entry = if indexed {
            file.write_all(&WAV_GAP_CHUNK)?;
            file.write_all(&WAV_GAP_INDEX_BYTES.to_le_bytes())?;
            file.stream_position()?
        } else {
            0
        };
        let gap_end = if indexed {
            file.seek(SeekFrom::Current(i64::from(WAV_GAP_INDEX_BYTES)))?
        } else {
            0
        };
        let origin_position = if indexed {
            file.write_all(&WAV_CLOCK_CHUNK)?;
            file.write_all(&8u32.to_le_bytes())?;
            let position = file.stream_position()?;
            file.write_all(&0u64.to_le_bytes())?;
            Some(position)
        } else {
            None
        };
        file.write_all(&header[data_header..])?;
        let data_start = file.stream_position()?;
        let mut writer = Self {
            file,
            channels: spec.channels,
            data_start,
            data_bytes: 0,
            gap_entry,
            gap_end,
            origin_position,
        };
        writer.flush()?;
        Ok(writer)
    }

    /// Store the clock in the same file before any indexed PCM can reach disk.
    pub(crate) fn set_origin(&mut self, offset_ms: u64) -> io::Result<()> {
        if let Some(position) = self.origin_position.take() {
            let encoded = offset_ms
                .checked_add(1)
                .ok_or_else(|| io::Error::other("The system sound clock is out of range."))?;
            self.file.seek(SeekFrom::Start(position))?;
            self.file.write_all(&encoded.to_le_bytes())?;
            self.file.seek(SeekFrom::Start(self.data_start))?;
        }
        Ok(())
    }

    pub(crate) fn write_sample(&mut self, sample: i16) -> io::Result<()> {
        self.write_pcm(&sample.to_le_bytes())
    }

    pub(crate) fn write_pcm(&mut self, bytes: &[u8]) -> io::Result<()> {
        let total = u64::from(self.data_bytes) + bytes.len() as u64;
        if total + self.data_start - 8 > u64::from(u32::MAX) {
            return Err(io::Error::other(
                "The system sound exceeds the WAV size limit.",
            ));
        }
        self.file.write_all(bytes)?;
        self.data_bytes = total as u32;
        Ok(())
    }

    /// Leave any retained silence as a hole in the new staging file and
    /// append the admitted PipeWire packet with one PCM write.
    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    pub(crate) fn write_sparse_pcm(&mut self, gap_frames: u64, bytes: &[u8]) -> io::Result<()> {
        let start = gap_frames
            .checked_mul(2 * u64::from(self.channels))
            .and_then(|gap| gap.checked_add(u64::from(self.data_bytes)));
        let Some((start, end)) = start.and_then(|start| {
            let end = start.checked_add(bytes.len() as u64)?;
            (end <= u64::from(u32::MAX) - (self.data_start - 8)).then_some((start, end))
        }) else {
            return Err(io::Error::other(
                "The system sound exceeds the WAV size limit.",
            ));
        };
        if gap_frames != 0 {
            self.file.seek(SeekFrom::Start(self.data_start + start))?;
        }
        self.file.write_all(bytes)?;
        self.data_bytes = end as u32;
        Ok(())
    }

    pub(crate) fn write_silence(&mut self, frames: u64) -> io::Result<()> {
        let zeros = [0; 4096];
        let mut bytes = frames.saturating_mul(2 * u64::from(self.channels));
        while bytes != 0 {
            let count = bytes.min(zeros.len() as u64) as usize;
            self.write_pcm(&zeros[..count])?;
            bytes -= count as u64;
        }
        Ok(())
    }

    pub(crate) fn write_gap(&mut self, frames: u64) -> io::Result<()> {
        if frames == 0 {
            return Ok(());
        }
        if self.gap_entry >= self.gap_end {
            return Err(io::Error::other("The system sound gap index is full."));
        }
        let physical_frame = u64::from(self.data_bytes) / (2 * u64::from(self.channels));
        self.file.seek(SeekFrom::Start(self.gap_entry))?;
        let mut entry = [0; WAV_GAP_ENTRY_BYTES as usize];
        entry[..8].copy_from_slice(&physical_frame.to_le_bytes());
        entry[8..].copy_from_slice(&frames.to_le_bytes());
        self.file.write_all(&entry)?;
        self.file.seek(SeekFrom::Start(
            self.data_start + u64::from(self.data_bytes),
        ))?;
        self.gap_entry += u64::from(WAV_GAP_ENTRY_BYTES);
        Ok(())
    }

    pub(crate) fn flush(&mut self) -> io::Result<()> {
        let end = self.data_start + u64::from(self.data_bytes);
        let riff_size = (end - 8) as u32;
        self.file.seek(SeekFrom::Start(4))?;
        self.file.write_all(&riff_size.to_le_bytes())?;
        self.file.seek(SeekFrom::Start(self.data_start - 4))?;
        self.file.write_all(&self.data_bytes.to_le_bytes())?;
        self.file.seek(SeekFrom::Start(end))?;
        self.file.flush()
    }

    pub(crate) fn finalize(mut self) -> io::Result<()> {
        self.flush()
    }
}
