//! Parsing and repair of the append-only JSONL journal.

use std::path::Path;

use serde::{Deserialize, Serialize};

mod pause_end;
mod read_file;
mod repair;

pub(crate) use repair::repair_torn;

use crate::contract::{
    valid_receipt, CaptureManifest, CaptureStart, Checkpoint, ManifestError, OpenCheckpoint,
    RecoveryReceipt, SCHEMA,
};
use crate::manifest::{
    checkpoint_name, is_plain_dir, is_plain_regular_file, staging_name, valid_capture_id,
    MANIFEST_FILE,
};
use crate::pause::PauseSpans;
use crate::stitch::plan::MAX_TAKE_MS;
use read_file::read_nofollow;
#[cfg(test)]
use read_file::MAX_MANIFEST_BYTES;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Entry {
    Start(CaptureStart),
    Open(OpenCheckpoint),
    Checkpoint(Checkpoint),
    PauseStart {
        at_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dropped_open_sequence: Option<u64>,
    },
    PauseEnd {
        at_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resumed_sequence: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resumed_camera_generation: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        settings_cut: Option<crate::SettingsCut>,
    },
    DiscardEmptyOpen {
        sequence: u64,
        at_ms: u64,
    },
    Receipt(RecoveryReceipt),
}

pub(crate) fn read(root: &Path) -> Result<CaptureManifest, ManifestError> {
    let path = root.join(MANIFEST_FILE);
    if !is_plain_dir(root)? || !is_plain_regular_file(&path)? {
        return Err(ManifestError::Invalid(
            crate::journal_problem::MANIFEST_NOT_LOCAL.into(),
        ));
    }
    let bytes = read_nofollow(&path)?;
    let mut state = ParseState::default();
    let mut offset = 0;
    let mut line_no = 1;
    while offset < bytes.len() {
        let rest = &bytes[offset..];
        let Some(newline) = rest.iter().position(|byte| *byte == b'\n') else {
            // A JSONL record is committed only after its newline and sync. Preserve no
            // matter how parseable these bytes look: this is a crash boundary.
            state.torn_tail = Some(rest.to_vec());
            break;
        };
        let line = &rest[..newline];
        let next = offset + newline + 1;
        if !line.is_empty() {
            let entry = serde_json::from_slice(line)
                .map_err(|error| ManifestError::Corrupt(format!("line {line_no}: {error}")))?;
            state.apply(entry)?;
        }
        offset = next;
        line_no += 1;
    }
    state.finish(bytes[..offset].to_vec())
}

#[derive(Default)]
struct ParseState {
    start: Option<CaptureStart>,
    checkpoints: Vec<Checkpoint>,
    pauses: PauseSpans,
    settings_cuts: Vec<crate::SettingsCut>,
    receipt: Option<RecoveryReceipt>,
    openings: Vec<OpenCheckpoint>,
    torn_tail: Option<Vec<u8>>,
}

impl ParseState {
    fn apply(&mut self, entry: Entry) -> Result<(), ManifestError> {
        match entry {
            Entry::Start(start)
                if self.start.is_none()
                    && start.schema == SCHEMA
                    && start.valid_output_cadence()
                    && valid_capture_id(&start.capture_id) =>
            {
                self.start = Some(start)
            }
            Entry::Start(_) => {
                return Err(ManifestError::Corrupt("invalid or duplicate start".into()))
            }
            Entry::Open(open) => {
                if self.start.is_none()
                    || self.receipt.is_some()
                    || open.staging != staging_name(open.sequence)
                {
                    return Err(ManifestError::Corrupt("invalid open checkpoint".into()));
                }
                if open.sequence != self.checkpoints.len() as u64 || !self.openings.is_empty() {
                    return Err(ManifestError::Corrupt(
                        "stale or duplicate open checkpoint".into(),
                    ));
                }
                if !self.pauses.is_empty()
                    && (self.pauses.open_start_ms().is_some()
                        || open.start_ms > MAX_TAKE_MS
                        || self
                            .pauses
                            .last_end_ms()
                            .is_some_and(|end| open.start_ms < end))
                {
                    return Err(ManifestError::Corrupt(
                        "open checkpoint conflicts with pause state or bounds".into(),
                    ));
                }
                self.openings.push(open);
            }
            Entry::Checkpoint(checkpoint) => {
                // A part is always the fixed leaf of its own sequence inside the
                // recording's checkpoints folder; any other name (another
                // folder, `..`, an absolute path) is refused before anything
                // can open it.
                if checkpoint.file != checkpoint_name(checkpoint.sequence) {
                    return Err(ManifestError::Corrupt(
                        crate::journal_problem::OUTSIDE_PART_REFUSED.into(),
                    ));
                }
                if self.start.is_none()
                    || self.receipt.is_some()
                    || (!self.pauses.is_empty()
                        && (self.pauses.open_start_ms().is_some()
                            || checkpoint.facts.start_ms > MAX_TAKE_MS
                            || checkpoint.facts.end_ms > MAX_TAKE_MS
                            || checkpoint.facts.event_offset_ms > MAX_TAKE_MS
                            || self
                                .pauses
                                .last_end_ms()
                                .is_some_and(|end| checkpoint.facts.start_ms < end)))
                    || checkpoint.sequence != self.checkpoints.len() as u64
                    || checkpoint.file != checkpoint_name(checkpoint.sequence)
                    || checkpoint.held_last_frame_ms.is_some_and(|held_ms| {
                        checkpoint.sequence == 0
                            || held_ms == 0
                            || checkpoint
                                .facts
                                .end_ms
                                .checked_sub(checkpoint.facts.start_ms)
                                != Some(held_ms)
                            || checkpoint.media.is_none()
                    })
                    || !self
                        .openings
                        .iter()
                        .any(|open| open.sequence == checkpoint.sequence)
                {
                    return Err(ManifestError::Corrupt("invalid checkpoint entry".into()));
                }
                self.openings
                    .retain(|open| open.sequence != checkpoint.sequence);
                self.checkpoints.push(checkpoint);
            }
            Entry::PauseStart {
                at_ms,
                dropped_open_sequence,
            } => {
                if self.start.is_none() {
                    return Err(ManifestError::Corrupt("pause start without start".into()));
                }
                if self.receipt.is_some() {
                    return Err(ManifestError::Corrupt("pause entry after receipt".into()));
                }
                match dropped_open_sequence {
                    None => {
                        if !self.openings.is_empty() {
                            return Err(ManifestError::Corrupt(
                                "cannot pause while a checkpoint is open".into(),
                            ));
                        }
                    }
                    Some(seq) => {
                        if self.openings.len() != 1 || self.openings[0].sequence != seq {
                            return Err(ManifestError::Corrupt(
                                "pause start dropped sequence does not match open checkpoint"
                                    .into(),
                            ));
                        }
                        if at_ms < self.openings[0].start_ms {
                            return Err(ManifestError::Corrupt(
                                "pause start precedes open checkpoint start".into(),
                            ));
                        }
                    }
                }
                let last_end = self
                    .checkpoints
                    .last()
                    .map_or(0, |checkpoint| checkpoint.facts.end_ms);
                self.pauses
                    .push_open(at_ms, last_end)
                    .map_err(|error| ManifestError::Corrupt(error.to_string()))?;
                if dropped_open_sequence.is_some() {
                    self.openings.clear();
                }
            }
            Entry::PauseEnd {
                at_ms,
                resumed_sequence,
                resumed_camera_generation,
                settings_cut,
            } => self.apply_pause_end(
                at_ms,
                resumed_sequence,
                resumed_camera_generation,
                settings_cut,
            )?,
            Entry::DiscardEmptyOpen { sequence, at_ms } => {
                let Some(last) = self.checkpoints.last() else {
                    return Err(ManifestError::Corrupt(
                        "empty discard has no verified prefix".into(),
                    ));
                };
                let [open] = self.openings.as_slice() else {
                    return Err(ManifestError::Corrupt(
                        "empty discard has no single open checkpoint".into(),
                    ));
                };
                if self.receipt.is_some()
                    || self.pauses.open_start_ms().is_some()
                    || open.sequence != sequence
                    || sequence != self.checkpoints.len() as u64
                    || at_ms != open.start_ms
                    || at_ms > MAX_TAKE_MS
                    || at_ms < last.facts.end_ms
                {
                    return Err(ManifestError::Corrupt(
                        "invalid empty-open discard fact".into(),
                    ));
                }
                self.openings.clear();
            }
            Entry::Receipt(receipt)
                if self.start.is_some()
                    && self.receipt.is_none()
                    && valid_receipt(
                        &receipt,
                        &self.checkpoints,
                        !self.openings.is_empty(),
                        &self.pauses,
                    ) =>
            {
                self.receipt = Some(receipt)
            }
            Entry::Receipt(_) => {
                return Err(ManifestError::Corrupt(
                    "duplicate or premature receipt".into(),
                ))
            }
        }
        Ok(())
    }

    fn finish(self, valid_prefix: Vec<u8>) -> Result<CaptureManifest, ManifestError> {
        let start = self
            .start
            .ok_or_else(|| ManifestError::Corrupt("missing start entry".into()))?;
        Ok(CaptureManifest {
            start,
            checkpoints: self.checkpoints,
            receipt: self.receipt,
            pauses: self.pauses,
            settings_cuts: self.settings_cuts,
            openings: self.openings,
            torn_tail: self.torn_tail.is_some(),
            valid_prefix,
            torn_tail_bytes: self.torn_tail,
        })
    }
}

#[cfg(test)]
mod tests;
