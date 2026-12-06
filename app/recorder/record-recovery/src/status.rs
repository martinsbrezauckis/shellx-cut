//! Path-safe, read-only capture-recovery status projection.

use std::path::Path;

use serde::Serialize;

use crate::camera::{list_unsealed_camera_files, UnsealedCameraFile};
use crate::{read_manifest, RecoveryReceipt, RecoveryState};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptureRecoveryState {
    Complete,
    Recovered,
    Quarantined,
    Interrupted,
    OwnerAmbiguous,
    TornJournal,
    Corrupt,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReceiptStatus {
    pub state: RecoveryState,
    pub recovered_segments: u64,
    pub lost_tail_ms: Option<u64>,
    pub lost_tail_lower_bound_ms: u64,
    pub lost_tail_upper_bound_ms: Option<u64>,
    pub audio_first_packet_offset_ms: Option<u64>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CaptureRecoveryStatus {
    pub state: CaptureRecoveryState,
    pub checkpoints: u64,
    pub has_open_segment: bool,
    /// Elapsed video time filled by holding a verified earlier frame, not new
    /// screen pixels. Absent when the journal cannot be read.
    pub held_last_frame_ms: Option<u64>,
    pub receipt: Option<ReceiptStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub camera_files: Vec<UnsealedCameraFile>,
    /// Set when the journal failed a check: what Cut kept and one fixed
    /// sentence for the person. Absent for an intact journal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub journal_problem: Option<crate::JournalProblem>,
}

/// This reads only the local capture journal. It never probes, remuxes, renames,
/// signals, or otherwise changes a capture; callers must run recovery separately.
/// It also checks the parts on disk against the journal (a read-only hash) to
/// fill `journal_problem`; a caller that only needs the receipt, the part count
/// or the held-frame time uses `recovery_status_quick`.
pub fn recovery_status(root: &Path) -> CaptureRecoveryStatus {
    let mut status = recovery_status_quick(root);
    status.journal_problem = crate::journal_problem(root);
    // The held-frame time of a part that no longer verifies is not reported.
    if let Ok(manifest) = read_manifest(root) {
        let verified = crate::verified_checkpoint_count(root, &manifest);
        status.held_last_frame_ms = Some(held_ms(&manifest, verified as usize));
        if status.journal_problem.is_some() {
            project_verified(&mut status, verified);
        }
    }
    status
}

/// A journal that failed a check does not get to report its own numbers or
/// read as finished. The count is the verified prefix; a finished (or
/// recovered) receipt the files contradict, and a quarantined or preserved
/// receipt that claims more parts than verify, is not projected at all: the
/// row reads as `corrupt` (or keeps its torn-journal state) with no receipt.
/// A receipt that claims no more than verifies is kept as it is.
fn project_verified(status: &mut CaptureRecoveryStatus, verified: u64) {
    status.checkpoints = verified;
    let Some(receipt) = status.receipt.as_ref() else {
        return;
    };
    let untrusted = matches!(
        status.state,
        CaptureRecoveryState::Complete | CaptureRecoveryState::Recovered
    ) || receipt.recovered_segments > verified;
    if !untrusted {
        return;
    }
    status.receipt = None;
    if status.state != CaptureRecoveryState::TornJournal {
        status.state = CaptureRecoveryState::Corrupt;
    }
}

/// The same fields as `recovery_status` without the journal check: no part is
/// hashed and `journal_problem` is always absent. Every number in it is the
/// journal's own claim, unchecked: never use it for a length or a "saved"
/// statement shown to a person or an agent (use `recovery_status`).
pub fn recovery_status_quick(root: &Path) -> CaptureRecoveryStatus {
    let camera_files = list_unsealed_camera_files(root);
    let manifest = match read_manifest(root) {
        Ok(manifest) => manifest,
        Err(_) => {
            return CaptureRecoveryStatus {
                state: CaptureRecoveryState::Corrupt,
                checkpoints: 0,
                has_open_segment: false,
                held_last_frame_ms: None,
                receipt: None,
                camera_files,
                journal_problem: None,
            }
        }
    };
    let receipt = manifest.receipt.as_ref().map(receipt_status);
    let state = if manifest.has_torn_tail() {
        CaptureRecoveryState::TornJournal
    } else if let Some(receipt) = manifest.receipt.as_ref() {
        match receipt.state {
            RecoveryState::Complete => CaptureRecoveryState::Complete,
            RecoveryState::Recovered => CaptureRecoveryState::Recovered,
            RecoveryState::Quarantined => CaptureRecoveryState::Quarantined,
            RecoveryState::Interrupted => CaptureRecoveryState::Interrupted,
        }
    } else {
        // Status is contractually process-free. Startup recovery may make a
        // bounded owner observation before mutating, but this read verb never
        // invokes ps/sysctl (or platform-equivalent process APIs).
        CaptureRecoveryState::OwnerAmbiguous
    };
    CaptureRecoveryStatus {
        state,
        checkpoints: manifest.checkpoints.len() as u64,
        has_open_segment: manifest.has_open_segment(),
        held_last_frame_ms: Some(held_ms(&manifest, manifest.checkpoints.len())),
        receipt,
        camera_files,
        journal_problem: None,
    }
}

/// Held-frame time of the first `parts` checkpoints.
fn held_ms(manifest: &crate::CaptureManifest, parts: usize) -> u64 {
    manifest
        .checkpoints
        .iter()
        .take(parts)
        .filter_map(|checkpoint| checkpoint.held_last_frame_ms)
        .fold(0u64, u64::saturating_add)
}

fn receipt_status(receipt: &RecoveryReceipt) -> ReceiptStatus {
    ReceiptStatus {
        state: receipt.state.clone(),
        recovered_segments: receipt.recovered_segments,
        lost_tail_ms: receipt.lost_tail_ms,
        lost_tail_lower_bound_ms: receipt.lost_tail_lower_bound_ms,
        lost_tail_upper_bound_ms: receipt.lost_tail_upper_bound_ms,
        audio_first_packet_offset_ms: receipt.audio_first_packet_offset_ms,
        source: receipt.source.as_deref().and_then(safe_file_name),
    }
}

fn safe_file_name(value: &str) -> Option<String> {
    let path = Path::new(value);
    (path.file_name().and_then(|name| name.to_str()) == Some(value) && !value.contains(['/', '\\']))
        .then(|| value.to_string())
}
