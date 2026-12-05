//! A crash-safe copy of macOS system sound, written while the recording runs.
//!
//! The Core Audio tap keeps its PCM in memory and hands it over only at Stop,
//! so a forced quit, a crash or a failed Stop lost every second of system
//! sound. Once a second the recorder copies the new samples into a hidden
//! `.system-wav-*.part` file beside the microphone's own `.part` file; the WAV
//! header is brought up to date on every write. Recovery already makes a
//! playable copy of such a file. After a normal Stop the finished `system.wav`
//! is published as before and this copy is removed.
#![cfg_attr(
    not(all(target_os = "macos", feature = "capture-macos")),
    allow(dead_code)
)]

use crate::system_wav::SystemWavWriter;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(crate) struct TapGaps {
    pub(crate) sparse_leading: bool,
    /// Physical PCM frame within this buffer, and the omitted frame count.
    pub(crate) entries: Vec<(u64, u64)>,
}

pub(crate) struct SystemAudioSpool {
    out_dir: PathBuf,
    file: Option<(PathBuf, SystemWavWriter<BufWriter<File>>)>,
    /// Why the copy stopped, kept for the capture's debug record.
    failed: Option<String>,
}

/// The same sample format the final `system.wav` uses.
pub(crate) fn wav_format(channels: u32, rate: f64) -> (u16, u32) {
    let channels = channels.clamp(1, 8) as u16;
    let rate = if rate.is_finite() && (8_000.0..=384_000.0).contains(&rate) {
        rate.round() as u32
    } else {
        48_000
    };
    (channels, rate)
}

impl SystemAudioSpool {
    pub(crate) fn new(out_dir: &Path) -> Self {
        Self {
            out_dir: out_dir.to_path_buf(),
            file: None,
            failed: None,
        }
    }

    /// Append newly arrived samples. The first write starts the file with the
    /// silence before the first packet, exactly as the final `system.wav` does.
    pub(crate) fn append(
        &mut self,
        samples: &[f32],
        channels: u32,
        rate: f64,
        first_packet_offset_ms: Option<u64>,
        gaps: Option<&TapGaps>,
    ) {
        if samples.is_empty() || self.failed.is_some() {
            return;
        }
        if let Err(error) = self.write(samples, channels, rate, first_packet_offset_ms, gaps) {
            self.failed = Some(error);
        }
    }

    fn write(
        &mut self,
        samples: &[f32],
        channels: u32,
        rate: f64,
        first_packet_offset_ms: Option<u64>,
        gaps: Option<&TapGaps>,
    ) -> Result<(), String> {
        let (channels, sample_rate) = wav_format(channels, rate);
        if self.file.is_none() {
            let spec = hound::WavSpec {
                channels,
                sample_rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            self.file = Some(
                SystemWavWriter::stage(&self.out_dir, spec, gaps.is_some())
                    .map_err(|_| "The system sound copy could not be created.")?,
            );
            let (_, writer) = self.file.as_mut().expect("created above");
            // This writer pads leading silence from the recorder's origin.
            writer
                .set_origin(0)
                .map_err(|_| "The system sound clock could not be saved.")?;
            if let Some(offset_ms) = first_packet_offset_ms {
                let frames = crate::mic_timing::leading_silence_samples(offset_ms, sample_rate, 1);
                if gaps.is_some_and(|gaps| gaps.sparse_leading) {
                    writer.write_gap(frames)
                } else {
                    writer.write_silence(frames)
                }
                .map_err(|_| "The first system sound could not be placed.")?;
            }
        }
        let (_, writer) = self.file.as_mut().expect("created above");
        let failure = |_| "The system sound copy could not be saved.";
        let mut start = 0;
        for &(frame, omitted) in gaps.into_iter().flat_map(|gaps| &gaps.entries) {
            let end = usize::try_from(frame)
                .ok()
                .and_then(|frame| frame.checked_mul(usize::from(channels)))
                .filter(|&end| (start..samples.len()).contains(&end))
                .ok_or("The system sound gap falls outside its packet.")?;
            write_samples(writer, &samples[start..end]).map_err(failure)?;
            writer.write_gap(omitted).map_err(failure)?;
            start = end;
        }
        write_samples(writer, &samples[start..]).map_err(failure)?;
        writer.flush().map_err(failure)?;
        Ok(())
    }

    pub(crate) fn publish_tap(
        out_dir: &Path,
        samples: &[f32],
        channels: u32,
        rate: f64,
        first_packet_offset_ms: Option<u64>,
        gaps: Option<&TapGaps>,
    ) -> Result<(), String> {
        if !record_recovery::is_plain_dir(out_dir).unwrap_or(false) {
            return Err("The system sound folder could not be used.".into());
        }
        let mut staged = Self::new(out_dir);
        if let Err(error) = staged.write(samples, channels, rate, first_packet_offset_ms, gaps) {
            staged.discard();
            return Err(error);
        }
        let (path, writer) = staged.file.take().expect("system sound stage was created");
        let published = writer
            .finalize()
            .and_then(|()| record_recovery::publish_new_synced(&path, &out_dir.join("system.wav")));
        if published.is_err() {
            let _ = std::fs::remove_file(path);
            return Err("The system sound file could not be published.".into());
        }
        Ok(())
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// The finished `system.wav` exists: the copy is no longer needed.
    pub(crate) fn discard(mut self) {
        if let Some((path, writer)) = self.file.take() {
            drop(writer);
            let _ = std::fs::remove_file(path);
        }
    }

    /// Keep the copy for recovery (the final file could not be published).
    pub(crate) fn keep(mut self) {
        if let Some((_, writer)) = self.file.take() {
            let _ = writer.finalize();
        }
    }
}

fn write_samples(
    writer: &mut SystemWavWriter<BufWriter<File>>,
    samples: &[f32],
) -> std::io::Result<()> {
    for &sample in samples {
        writer.write_sample((sample.clamp(-1.0, 1.0) * 32767.0) as i16)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part_in(dir: &Path) -> Option<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(".system-wav-") && name.ends_with(".part"))
            })
    }

    #[test]
    fn the_copy_on_disk_is_a_readable_wav_after_every_write_without_a_finalize() {
        let dir = tempfile::tempdir().unwrap();
        let mut spool = SystemAudioSpool::new(dir.path());
        spool.append(&[], 2, 48_000.0, None, None);
        assert!(
            part_in(dir.path()).is_none(),
            "no file before the first sound"
        );
        spool.append(&[0.5; 960], 2, 48_000.0, Some(10), None);
        spool.append(&[0.25; 960], 2, 48_000.0, Some(10), None);
        let part = part_in(dir.path()).unwrap();
        // As after kill -9: the writer is never finalized, the file is read as is.
        let reader = hound::WavReader::open(&part).unwrap();
        assert_eq!(reader.spec().channels, 2);
        // 10 ms of leading silence (480 frames x 2 channels) + 1920 samples.
        assert_eq!(reader.len(), 960 + 1_920);
        std::mem::forget(spool);
    }

    #[test]
    fn discard_removes_the_copy_and_keep_leaves_it_finalized() {
        let dir = tempfile::tempdir().unwrap();
        let mut spool = SystemAudioSpool::new(dir.path());
        spool.append(&[0.1; 8], 1, 44_100.0, None, None);
        spool.discard();
        assert!(part_in(dir.path()).is_none());
        let mut spool = SystemAudioSpool::new(dir.path());
        spool.append(&[0.1; 8], 1, 1.0, None, None);
        spool.keep();
        let reader = hound::WavReader::open(part_in(dir.path()).unwrap()).unwrap();
        assert_eq!((reader.spec().sample_rate, reader.len()), (48_000, 8));
    }
}
