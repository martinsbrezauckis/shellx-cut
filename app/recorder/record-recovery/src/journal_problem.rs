//! A recording journal that fails one of its checks is not hidden from the
//! person. Recovery keeps only the parts it could check; this module turns what
//! the check found into one typed fact and ONE fixed Cut sentence.
//!
//! The sentence never carries the journal's own text, a path or an error
//! string (the error-text rule): only a fixed wording and two numbers Cut
//! measured itself. The fact is derived from what is on disk (the journal, its
//! receipt, the set-aside torn tail), so the same answer is there for the
//! status view, the pending notice and the recover reply.

use std::path::Path;

use serde::Serialize;

use crate::manifest::{
    checkpoint_name, checkpoint_path, is_local_checkpoint_file, is_plain_regular_file, sha256,
    MANIFEST_FILE,
};
use crate::{CaptureManifest, ManifestError, RecoveryState};

/// Fixed journal-only text of a refused checkpoint file name. Kept as a
/// constant so a journal problem can be told apart without reading the text.
pub(crate) const OUTSIDE_PART_REFUSED: &str = "invalid checkpoint sequence/path";
pub(crate) const MANIFEST_NOT_LOCAL: &str = "manifest root or file is not a local regular path";
pub(crate) const NOTE_CHANGED: &str =
    "interrupted capture: corrupt checkpoint quarantined; only verified prefix recovered";
pub(crate) const NOTE_MISSING: &str =
    "interrupted capture: missing or unsafe checkpoint was not moved; verified prefix recovered";
pub(crate) const ARTIFACT_OUTSIDE_FOLDER: &str =
    "stream fragment names a file that is not inside the recording folder";
pub(crate) const SESSION_TORN_TAIL: &str =
    "recording session journal has a torn final entry; read does not repair it";
pub(crate) const TORN_TAIL_FILE: &str = "capture.manifest.torn-tail.jsonl";

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JournalProblemKind {
    /// Entries are unreadable or out of order.
    Order,
    /// A part's bytes no longer match what the journal recorded about it.
    Changed,
    /// A part the journal names is gone, or is a link or not an ordinary file.
    Missing,
    /// The last entry was cut off.
    TornTail,
    /// The journal names a file that is not one of this recording's own parts.
    OutsideFolder,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct JournalProblem {
    pub kind: JournalProblemKind,
    pub parts_kept: u64,
    pub parts_dropped: u64,
    /// Length of the kept parts, on the recording's own (paused-time-free) clock.
    pub kept_ms: u64,
    /// The one sentence for the person and the agent.
    pub notice: String,
}

impl JournalProblem {
    pub fn new(
        kind: JournalProblemKind,
        parts_kept: u64,
        parts_dropped: u64,
        kept_ms: u64,
    ) -> Self {
        Self {
            kind,
            parts_kept,
            parts_dropped,
            kept_ms,
            notice: sentence(parts_kept, kept_ms),
        }
    }
}

fn sentence(parts_kept: u64, kept_ms: u64) -> String {
    let lead = "This recording's log is damaged or was changed.";
    if parts_kept == 0 {
        return format!("{lead} Cut could not match any part of it to what was recorded.");
    }
    let seconds = kept_ms / 1000;
    format!(
        "{lead} Cut kept the parts that still match what was recorded about them (up to {}:{:02}).",
        seconds / 60,
        seconds % 60
    )
}

/// What the journal of the capture folder `root` says is wrong with it, or
/// `None` when it passes every check (or there is no journal to check).
/// Reads only; never runs a media tool and never changes a file.
pub fn journal_problem(root: &Path) -> Option<JournalProblem> {
    manifest_problem(root).or_else(|| session_problem(root))
}

/// The pause-aware session journal (`recording-session.journal.jsonl`): it is
/// replayed read-only, and nothing in it is kept when it fails, because a
/// session journal is only ever consumed whole.
fn session_problem(root: &Path) -> Option<JournalProblem> {
    let leaf = root.join(crate::RECORDING_SESSION_JOURNAL_FILE);
    match std::fs::symlink_metadata(&leaf) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return None,
        Ok(_) => {}
    }
    let kind = match crate::RecordingSessionJournalFile::replay_in_folder(root) {
        Ok(_) => return None,
        Err(crate::SessionJournalError::Invalid(message)) => match message.as_str() {
            ARTIFACT_OUTSIDE_FOLDER => JournalProblemKind::OutsideFolder,
            SESSION_TORN_TAIL => JournalProblemKind::TornTail,
            _ if !crate::is_plain_regular_file(&leaf).unwrap_or(false) => {
                JournalProblemKind::OutsideFolder
            }
            _ => JournalProblemKind::Order,
        },
    };
    Some(JournalProblem::new(kind, 0, 0, 0))
}

fn manifest_problem(root: &Path) -> Option<JournalProblem> {
    match std::fs::symlink_metadata(root.join(MANIFEST_FILE)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        _ => {}
    }
    match crate::read_manifest(root) {
        Ok(manifest) => from_manifest(root, &manifest),
        Err(ManifestError::Corrupt(message)) if message == OUTSIDE_PART_REFUSED => Some(
            JournalProblem::new(JournalProblemKind::OutsideFolder, 0, 0, 0),
        ),
        Err(ManifestError::Invalid(message)) if message == MANIFEST_NOT_LOCAL => Some(
            JournalProblem::new(JournalProblemKind::OutsideFolder, 0, 0, 0),
        ),
        Err(ManifestError::Corrupt(_) | ManifestError::Invalid(_) | ManifestError::Json(_)) => {
            Some(JournalProblem::new(JournalProblemKind::Order, 0, 0, 0))
        }
        // A drive that cannot be read says nothing about the journal itself.
        Err(ManifestError::Io { .. } | ManifestError::StitchLimit(_)) => None,
    }
}

/// How many of the journal's checkpoints, from the first, verify on disk:
/// each is a plain regular file in the recording's own `checkpoints` folder,
/// has the recorded size and hashes to the recorded digest. Reads only; it
/// never moves a file (recovery quarantines, a status read must not). A journal
/// and a receipt that agree with each other prove nothing about the files, so
/// every count shown comes from this, never from the journal's own numbers.
pub fn verified_checkpoint_count(root: &Path, manifest: &CaptureManifest) -> u64 {
    let mut kept = 0;
    for checkpoint in &manifest.checkpoints {
        let path = checkpoint_path(root, checkpoint.sequence);
        let intact = checkpoint.file == checkpoint_name(checkpoint.sequence)
            && is_local_checkpoint_file(root, checkpoint.sequence).unwrap_or(false)
            && std::fs::symlink_metadata(&path)
                .is_ok_and(|metadata| metadata.len() == checkpoint.bytes)
            && sha256(&path).is_ok_and(|digest| digest == checkpoint.sha256);
        if !intact {
            break;
        }
        kept += 1;
    }
    kept
}

/// The file a terminal receipt names must be a plain regular file inside the
/// recording's own folder (the receipt reader already pins its name).
fn receipt_source_present(root: &Path, receipt: &crate::RecoveryReceipt) -> bool {
    receipt
        .source
        .as_deref()
        .is_none_or(|name| is_plain_regular_file(&root.join(name)).unwrap_or(false))
}

fn from_manifest(root: &Path, manifest: &CaptureManifest) -> Option<JournalProblem> {
    let total = manifest.checkpoints.len() as u64;
    let ms_of = |kept: u64| {
        kept.checked_sub(1)
            .and_then(|index| manifest.checkpoints.get(index as usize))
            .map_or(0, |checkpoint| {
                manifest.pause_spans().compact(checkpoint.facts.end_ms)
            })
    };
    if manifest.torn_tail {
        let verified = verified_checkpoint_count(root, manifest);
        return Some(JournalProblem::new(
            JournalProblemKind::TornTail,
            verified,
            total - verified,
            ms_of(verified),
        ));
    }
    // A capture still being written has no receipt and nothing to check yet.
    let receipt = manifest.receipt.as_ref()?;
    let verified = verified_checkpoint_count(root, manifest);
    // Every count comes from the verified prefix, never from the receipt's own
    // number: a receipt that agrees with its journal proves nothing about the
    // files. A listed checkpoint that does not verify is a problem whatever the
    // receipt claims.
    let kept = verified;
    let contradicted = verified < total || !receipt_source_present(root, receipt);
    let kind = if receipt.state == RecoveryState::Quarantined || receipt.note == NOTE_CHANGED {
        JournalProblemKind::Changed
    } else if receipt.note == NOTE_MISSING {
        JournalProblemKind::Missing
    } else if crate::is_plain_regular_file(&root.join("quarantine").join(TORN_TAIL_FILE))
        .unwrap_or(false)
    {
        // The unfinished last entry was set aside when the journal was sealed.
        JournalProblemKind::TornTail
    } else if contradicted {
        // A receipt the files on disk contradict (a missing or changed part,
        // or a missing result file) is a changed recording, whatever it says.
        JournalProblemKind::Changed
    } else {
        return None;
    };
    Some(JournalProblem::new(kind, kept, total - kept, ms_of(kept)))
}
