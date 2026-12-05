//! Private compact audio staging for a completed pause-session projection.
//!
//! The normal recording contract keeps microphone and process-loopback WAVs as
//! separate siblings of `source.mp4`. This module preserves that contract: it
//! joins only exact sidecar-verified per-run leaves, writes `mic.wav` and/or
//! `system.wav` without replacement, and keeps system first-packet timing.
use crate::screen_record::windows_pause_input_sidecar::VerifiedInputAudio;
use cut_core::{error_codes, CutError};
use record_recovery::{
    is_plain_regular_file, publish_new_synced, CaptureRoot, PrivateStaging,
    RecordingSessionJournal, RecordingStream,
};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
mod contract;
pub(super) use contract::ProjectionAudioContract;
use contract::ProjectionAudioLeaf;
const MICROPHONE_FILE: &str = "mic.wav";
const SYSTEM_FILE: &str = "system.wav";
const RESTORE_AUDIO: &str = "Keep the recording folder and restore its original audio from a matching backup, or report this message to support.";
const REPORT: &str =
    "Keep the recording folder and report this message to support before trying recovery again.";
const CHECK_ACCESS: &str =
    "Check access and free space in the recording folder, then try recovery again.";
pub(super) struct PreparedPauseProjectionAudio {
    tracks: Vec<PreparedTrack>,
    contract: ProjectionAudioContract,
}
struct PreparedTrack {
    leaf: ProjectionAudioLeaf,
    stage: PrivateStaging,
    first_packet_offset_ms: Option<u64>,
}

impl PreparedPauseProjectionAudio {
    pub(super) fn prepare(
        capture_dir: &Path,
        root: &CaptureRoot,
        capture_id: &str,
        journal: &RecordingSessionJournal,
    ) -> Result<Self, CutError> {
        let sources = crate::screen_record::windows_pause_input_sidecar::verified_audio_sources(
            root, capture_id, journal,
        )
        .map_err(|error| refusal(error, RESTORE_AUDIO))?;
        let declared_audio = journal.intent().requested_streams.iter().any(|stream| {
            matches!(
                stream,
                RecordingStream::MicrophoneAudio | RecordingStream::SystemAudio
            )
        });
        if declared_audio && sources.is_empty() {
            return Err(refusal(
                "the requested recording audio has no verified WAV files",
                RESTORE_AUDIO,
            ));
        }
        let mut tracks = Vec::new();
        for (stream, file_name) in [
            (RecordingStream::MicrophoneAudio, MICROPHONE_FILE),
            (RecordingStream::SystemAudio, SYSTEM_FILE),
        ] {
            let sources = sources
                .iter()
                .filter(|source| source.stream() == stream)
                .cloned()
                .collect::<Vec<_>>();
            if sources.is_empty() {
                continue;
            }
            let stage = PrivateStaging::create(capture_dir, "pause-projection-audio", file_name)
                .map_err(|error| {
                    refusal(
                        format!("{file_name} could not be prepared: {error}"),
                        CHECK_ACCESS,
                    )
                })?;
            stage_track(capture_dir, stage.path(), stream, &sources)?;
            let leaf = ProjectionAudioLeaf::from_local(file_name, stage.path())?;
            let first_packet_offset_ms = (stream == RecordingStream::SystemAudio)
                .then(|| {
                    sources[0]
                        .logical_start_ms()
                        .checked_add(sources[0].native_ready_offset_ms())
                        .ok_or_else(|| {
                            refusal(
                                "the system audio start time exceeds the supported range",
                                REPORT,
                            )
                        })
                })
                .transpose()?;
            tracks.push(PreparedTrack {
                leaf,
                stage,
                first_packet_offset_ms,
            });
        }
        let microphone = tracks
            .iter()
            .find(|track| track.leaf.file_name() == MICROPHONE_FILE)
            .map(|track| track.leaf.clone());
        let system = tracks
            .iter()
            .find(|track| track.leaf.file_name() == SYSTEM_FILE)
            .map(|track| (track.leaf.clone(), track.first_packet_offset_ms));
        let contract = ProjectionAudioContract::new(microphone, system)?;
        Ok(Self { tracks, contract })
    }

    pub(super) fn microphone_file(&self) -> Option<&'static str> {
        self.contract.microphone_file()
    }

    pub(super) fn contract(&self) -> &ProjectionAudioContract {
        &self.contract
    }

    pub(super) fn verify_published(&self, capture_dir: &Path) -> Result<(), CutError> {
        self.contract.verify_published(capture_dir)
    }

    pub(super) fn publish(&self, capture_dir: &Path) -> Result<(), CutError> {
        for track in &self.tracks {
            let output = capture_dir.join(track.leaf.file_name());
            match std::fs::symlink_metadata(&output) {
                Ok(_) => {
                    self.contract.verify_leaf(&output, &track.leaf)?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    publish_new_synced(track.stage.path(), &output).map_err(audio_error)?;
                }
                Err(error) => return Err(audio_error(error)),
            }
        }
        self.contract.publish_system_timing(capture_dir)?;
        self.verify_published(capture_dir)
    }
}

fn stage_track(
    capture_dir: &Path,
    output: &Path,
    stream: RecordingStream,
    sources: &[VerifiedInputAudio],
) -> Result<(), CutError> {
    let mut sources = sources.to_vec();
    sources.sort_by_key(VerifiedInputAudio::logical_start_ms);
    let system_first_packet_at = (stream == RecordingStream::SystemAudio)
        .then(|| {
            sources[0]
                .logical_start_ms()
                .checked_add(sources[0].native_ready_offset_ms())
                .ok_or_else(|| {
                    refusal(
                        "the system audio start time exceeds the supported range",
                        REPORT,
                    )
                })
        })
        .transpose()?;
    let mut writer: Option<hound::WavWriter<std::io::BufWriter<File>>> = None;
    let mut output_spec: Option<hound::WavSpec> = None;
    let mut written_samples = 0_u64;
    for source in &sources {
        let mut reader =
            hound::WavReader::new(open_local(&capture_dir.join(source.artifact()))?)
                .map_err(|_| refusal("a recording audio file is damaged", RESTORE_AUDIO))?;
        let spec = reader.spec();
        if spec.sample_format != hound::SampleFormat::Int
            || spec.bits_per_sample != 16
            || spec.sample_rate == 0
            || spec.channels == 0
        {
            return Err(refusal(
                "the recording audio uses a format that cannot be joined",
                RESTORE_AUDIO,
            ));
        }
        if reader.duration() == 0
            || duration_ms(&reader)? != source.media_duration_ms()
            || output_spec.is_some_and(|existing| existing != spec)
        {
            return Err(refusal(
                "the recording audio duration or format differs from its saved information",
                RESTORE_AUDIO,
            ));
        }
        if writer.is_none() {
            writer = Some(hound::WavWriter::create(output, spec).map_err(|_| {
                refusal(
                    "the recording audio file could not be created",
                    CHECK_ACCESS,
                )
            })?);
            output_spec = Some(spec);
        }
        let start_ms = if let Some(first_packet_at) = system_first_packet_at {
            source
                .logical_start_ms()
                .checked_add(source.native_ready_offset_ms())
                .and_then(|at| at.checked_sub(first_packet_at))
                .ok_or_else(|| refusal("the system audio start time is inconsistent", REPORT))?
        } else {
            source.logical_start_ms()
        };
        let desired_samples = start_ms
            .checked_mul(u64::from(spec.sample_rate))
            .and_then(|frames| frames.checked_div(1_000))
            .and_then(|frames| frames.checked_mul(u64::from(spec.channels)))
            .ok_or_else(|| refusal("the audio start time exceeds the supported range", REPORT))?;
        if written_samples > desired_samples {
            return Err(refusal("the recorded audio parts overlap in time", REPORT));
        }
        let writer = writer.as_mut().expect("writer initialized above");
        for _ in written_samples..desired_samples {
            writer
                .write_sample(0_i16)
                .map_err(|_| refusal("the recording audio could not be saved", CHECK_ACCESS))?;
        }
        written_samples = desired_samples;
        for sample in reader.samples::<i16>() {
            writer
                .write_sample(
                    sample.map_err(|_| {
                        refusal("the recording audio could not be read", RESTORE_AUDIO)
                    })?,
                )
                .map_err(|_| refusal("the recording audio could not be saved", CHECK_ACCESS))?;
            written_samples = written_samples.checked_add(1).ok_or_else(|| {
                refusal("the recording audio exceeds the supported length", REPORT)
            })?;
        }
        let mut file = reader.into_inner();
        verify_reopened_source(&mut file, source)?;
    }
    writer
        .ok_or_else(|| refusal("no recording audio files were selected", REPORT))?
        .finalize()
        .map_err(|_| refusal("the recording audio could not be finished", CHECK_ACCESS))?;
    Ok(())
}

fn verify_reopened_source(file: &mut File, source: &VerifiedInputAudio) -> Result<(), CutError> {
    let metadata = file.metadata().map_err(audio_error)?;
    if metadata.len() != source.bytes() {
        return Err(refusal(
            "the recording audio file changed size while it was being prepared",
            RESTORE_AUDIO,
        ));
    }
    file.seek(SeekFrom::Start(0)).map_err(audio_error)?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(audio_error)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    (format!("{:x}", digest.finalize()) == source.sha256())
        .then_some(())
        .ok_or_else(|| {
            refusal(
                "the recording audio file changed while it was being prepared",
                RESTORE_AUDIO,
            )
        })
}

fn duration_ms<R: Read>(reader: &hound::WavReader<R>) -> Result<u64, CutError> {
    u64::from(reader.duration())
        .checked_mul(1_000)
        .and_then(|frames| frames.checked_div(u64::from(reader.spec().sample_rate)))
        .filter(|duration| *duration > 0)
        .ok_or_else(|| refusal("the recording audio has no usable duration", RESTORE_AUDIO))
}

fn open_local(path: &Path) -> Result<File, CutError> {
    if !is_plain_regular_file(path).map_err(|error| refusal(error.to_string(), CHECK_ACCESS))? {
        return Err(refusal(
            "the recording audio file is missing, linked, or not a regular file",
            RESTORE_AUDIO,
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(audio_error)?;
    {
        let metadata = file.metadata().map_err(audio_error)?;
        metadata.is_file() && !is_reparse(&metadata)
    }
    .then_some(file)
    .ok_or_else(|| {
        refusal(
            "the opened recording audio is not a regular file",
            RESTORE_AUDIO,
        )
    })
}

/// Only a name-surrogate reparse point (symbolic link, junction) names another
/// entry. Cloud placeholders, compressed and deduplicated files are the file
/// itself, so they are not refused here (the shared project-file rule).
fn is_reparse(metadata: &std::fs::Metadata) -> bool {
    cut_core::reparse::names_another_entry(metadata)
}

fn read_nofollow(path: &Path) -> Result<Vec<u8>, CutError> {
    let mut file = open_local(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(audio_error)?;
    Ok(bytes)
}

fn audio_error(_error: std::io::Error) -> CutError {
    refusal("The recording audio could not be accessed.", CHECK_ACCESS)
}

fn invalid(detail: impl Into<String>) -> CutError {
    refusal(detail, REPORT)
}
fn refusal(_detail: impl Into<String>, action: &str) -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        "the paused recording audio could not be prepared",
        "The paused recording audio could not be prepared.",
    )
    .with_suggested_action(action)
}

#[cfg(test)]
#[path = "audio_tests.rs"]
mod tests;
