//! Hash-verified recovery for an already-private voiceover WAV leaf.

use std::fs;
use std::io::Read;
use std::path::Path;

use cut_core::{error_codes, CutError};
use record_capture::VoiceoverArtifact;
use record_recovery::CaptureRoot;
use sha2::{Digest, Sha256};

use super::journal::{
    VoiceoverSealedArtifact, VoiceoverTakeJournalEntry, VoiceoverTakePhase, VoiceoverTerminalResult,
};
use super::journal_io::VoiceoverTakeJournalFile;
use super::session::{VoiceoverRecoveredTake, WAV_LEAF};

pub(super) fn recover(
    journal: &mut VoiceoverTakeJournalFile,
    root: &CaptureRoot,
    take_id: &str,
) -> Result<VoiceoverRecoveredTake, CutError> {
    let (sealed, terminal) = {
        let state = journal.state();
        (state.sealed.clone(), state.terminal)
    };
    if let (Some(artifact), Some(result)) = (sealed.as_ref(), terminal) {
        if !matches!(
            result,
            VoiceoverTerminalResult::Saved | VoiceoverTerminalResult::DeviceLostSavedPrefix
        ) {
            return Err(io_error(
                "recovered sealed voiceover has a non-placeable terminal result",
             "Keep the project and recording intact, then report the take request id and failure details."));
        }
        verify_sealed(root, take_id, artifact)?;
        return Ok(VoiceoverRecoveredTake::CommitEligible(artifact.clone()));
    }
    if let Some(artifact) = sealed.as_ref() {
        verify_sealed(root, take_id, artifact)?;
        journal.append(VoiceoverTakeJournalEntry::Terminal {
            result: terminal_for(artifact),
        })?;
        return Ok(VoiceoverRecoveredTake::CommitEligible(artifact.clone()));
    }
    if let Some(result) = terminal {
        return Ok(VoiceoverRecoveredTake::Terminal(result));
    }
    let bridge_epoch = journal.state().bridge_epoch;
    journal.append(VoiceoverTakeJournalEntry::Phase {
        phase: VoiceoverTakePhase::Finalizing,
        bridge_epoch,
    })?;
    journal.append(VoiceoverTakeJournalEntry::Terminal {
        result: VoiceoverTerminalResult::Interrupted,
    })?;
    Ok(VoiceoverRecoveredTake::Interrupted)
}

pub(super) fn artifact_facts(
    artifact: &VoiceoverArtifact,
    device_lost_after_prefix: bool,
) -> Result<VoiceoverSealedArtifact, CutError> {
    let facts = VoiceoverSealedArtifact {
        sha256: artifact.sha256.clone(),
        bytes: artifact.bytes,
        duration_ms: artifact.duration_ms,
        sample_rate_hz: artifact.sample_rate_hz,
        channels: artifact.channels,
        device_lost_after_prefix,
    };
    facts.validate()?;
    Ok(facts)
}

fn terminal_for(artifact: &VoiceoverSealedArtifact) -> VoiceoverTerminalResult {
    if artifact.device_lost_after_prefix {
        VoiceoverTerminalResult::DeviceLostSavedPrefix
    } else {
        VoiceoverTerminalResult::Saved
    }
}

fn verify_sealed(
    root: &CaptureRoot,
    take_id: &str,
    artifact: &VoiceoverSealedArtifact,
) -> Result<(), CutError> {
    let path = root
        .capture_file(take_id, WAV_LEAF)
        .map_err(|_| io_error("derive the recovered voiceover WAV leaf", "Keep the project and recording intact, then report the take request id and failure details."))?;
    verify_artifact(&path, artifact)
}

fn verify_artifact(path: &Path, expected: &VoiceoverSealedArtifact) -> Result<(), CutError> {
    let mut file = open_artifact_nofollow(path)?;
    let metadata = file
        .metadata()
        .map_err(|_| io_error("inspect a recovered voiceover artifact", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?;
    if !metadata.file_type().is_file()
        || metadata.file_type().is_symlink()
        || is_reparse(&metadata)
        || metadata.len() != expected.bytes
    {
        return Err(io_error(
            "recovered voiceover artifact is not its sealed local file",
         "Keep the project and recording intact, then report the take request id and failure details."));
    }
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| io_error("hash a recovered voiceover artifact", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    (format!("{:x}", digest.finalize()) == expected.sha256)
        .then_some(())
        .ok_or_else(|| io_error("recovered voiceover artifact hash does not match the journal", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))
}

fn open_artifact_nofollow(path: &Path) -> Result<fs::File, CutError> {
    let mut options = fs::OpenOptions::new();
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
    options
        .open(path)
        .map_err(|_| io_error("open a recovered voiceover artifact without following links", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues."))
}

/// Only a name-surrogate reparse point (symbolic link, junction) names another
/// entry. Cloud placeholders, compressed and deduplicated files are the file
/// itself, so they are not refused here (the shared project-file rule).
fn is_reparse(metadata: &fs::Metadata) -> bool {
    cut_core::reparse::names_another_entry(metadata)
}

pub(super) fn reject_existing_wav(path: &Path) -> Result<(), CutError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(io_error("private voiceover WAV leaf already exists", "Keep the project and recording intact, then report the take request id and failure details.")),
        Err(_) => Err(io_error("inspect private voiceover WAV leaf", "Check disk space and project folder access; keep the recording intact and report the take request id if the problem continues.")),
    }
}

pub(super) fn io_error(detail: impl Into<String>, action: &str) -> CutError {
    let detail = detail.into();
    tracing::warn!(detail = %detail, "voiceover recovery detail");
    CutError::new(
        error_codes::IO,
        "The recording could not be recovered",
        "Cut could not complete the recording recovery",
    )
    .with_suggested_action(action)
}

#[cfg(test)]
mod refusal_word_tests {
    #[test]
    fn recording_recovery_failure_is_plain() {
        let error = super::io_error("internal example", "Keep the recording.");
        assert_eq!(error.message, "The recording could not be recovered");
        assert_eq!(error.cause, "Cut could not complete the recording recovery");
        assert!(!error.message.contains("lifecycle"));
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Keep the recording.")
        );
    }
}
