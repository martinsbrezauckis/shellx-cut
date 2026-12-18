//! Pause spans on the capture clock, bounded validation, and journal updates.

use serde::{Deserialize, Serialize};

use crate::contract::ManifestError;
use crate::journal::Entry;
use crate::manifest::ManifestOwner;
use crate::stitch::plan::MAX_TAKE_MS;

/// Maximum number of pause spans admitted in a single capture manifest.
/// Bounding the count prevents a planted manifest from driving quadratic or
/// excessive work in downstream joiners and clock mappers.
pub const MAX_PAUSE_SPANS: usize = 4_096;

/// One closed pause span `[start_ms, end_ms]` on the capture clock.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PauseSpan {
    pub start_ms: u64,
    pub end_ms: u64,
}

impl PauseSpan {
    /// Validate and construct one closed pause span on the capture clock.
    pub fn new(start_ms: u64, end_ms: u64) -> Result<Self, ManifestError> {
        if start_ms > MAX_TAKE_MS || end_ms > MAX_TAKE_MS {
            return Err(ManifestError::Invalid(format!(
                "pause span exceeds maximum recording duration ({MAX_TAKE_MS} ms)"
            )));
        }
        if end_ms < start_ms {
            return Err(ManifestError::Invalid(format!(
                "pause span ends before it starts ({end_ms} < {start_ms})"
            )));
        }
        Ok(Self { start_ms, end_ms })
    }

    /// Length of this pause span in milliseconds.
    pub fn duration_ms(self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }
}

/// Ordered, non-overlapping, bounded pause spans on the capture clock, plus an
/// optional trailing open pause when a capture ended or died while paused.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PauseSpans {
    spans: Vec<PauseSpan>,
    prefix_paused_ms: Vec<u64>,
    total_paused_ms: u64,
    open_start_ms: Option<u64>,
}

impl PauseSpans {
    /// Empty pause list (zero paused time; `compact(t) == t`).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Validate and build a pause list from closed spans.
    pub fn new(spans: Vec<PauseSpan>) -> Result<Self, ManifestError> {
        Self::with_open(spans, None)
    }

    /// Validate and build a pause list with an optional trailing open pause.
    pub fn with_open(
        spans: Vec<PauseSpan>,
        open_start_ms: Option<u64>,
    ) -> Result<Self, ManifestError> {
        let total_count = spans
            .len()
            .saturating_add(usize::from(open_start_ms.is_some()));
        if total_count > MAX_PAUSE_SPANS {
            return Err(ManifestError::Invalid(format!(
                "too many pause spans ({total_count} exceeds limit {MAX_PAUSE_SPANS})"
            )));
        }
        let mut prefix_paused_ms = Vec::with_capacity(spans.len());
        let mut total_paused_ms = 0u64;
        let mut prev_end_ms = 0u64;
        for (index, span) in spans.iter().enumerate() {
            if span.start_ms > MAX_TAKE_MS || span.end_ms > MAX_TAKE_MS {
                return Err(ManifestError::Invalid(format!(
                    "pause span {index} exceeds maximum recording duration ({MAX_TAKE_MS} ms)"
                )));
            }
            if span.end_ms < span.start_ms {
                return Err(ManifestError::Invalid(format!(
                    "pause span {index} ends before it starts ({} < {})",
                    span.end_ms, span.start_ms
                )));
            }
            if index > 0 && span.start_ms < prev_end_ms {
                return Err(ManifestError::Invalid(format!(
                    "pause span {index} overlaps or precedes prior pause ({} < {prev_end_ms})",
                    span.start_ms
                )));
            }
            let duration = span.end_ms - span.start_ms;
            total_paused_ms = total_paused_ms
                .checked_add(duration)
                .filter(|sum| *sum <= MAX_TAKE_MS)
                .ok_or_else(|| {
                    ManifestError::Invalid("total paused duration overflows capture limit".into())
                })?;
            prefix_paused_ms.push(total_paused_ms);
            prev_end_ms = span.end_ms;
        }
        if let Some(open) = open_start_ms {
            if open > MAX_TAKE_MS {
                return Err(ManifestError::Invalid(format!(
                    "open pause start exceeds maximum recording duration ({MAX_TAKE_MS} ms)"
                )));
            }
            if !spans.is_empty() && open < prev_end_ms {
                return Err(ManifestError::Invalid(format!(
                    "open pause overlaps or precedes prior pause ({open} < {prev_end_ms})"
                )));
            }
        }
        Ok(Self {
            spans,
            prefix_paused_ms,
            total_paused_ms,
            open_start_ms,
        })
    }

    /// All closed pause spans in chronological order.
    pub fn spans(&self) -> &[PauseSpan] {
        &self.spans
    }

    pub fn open_start_ms(&self) -> Option<u64> {
        self.open_start_ms
    }

    pub(crate) fn last_end_ms(&self) -> Option<u64> {
        self.spans.last().map(|span| span.end_ms)
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty() && self.open_start_ms.is_none()
    }

    /// Total duration of all closed pause spans in milliseconds.
    pub fn total_paused_ms(&self) -> u64 {
        self.total_paused_ms
    }

    /// Total paused milliseconds up to `recording_end_ms`, including any
    /// trailing unended pause clamped at `recording_end_ms`.
    pub fn total_paused_ms_at(&self, recording_end_ms: u64) -> u64 {
        let trailing = self
            .open_start_ms
            .map_or(0, |open| recording_end_ms.saturating_sub(open));
        self.total_paused_ms.saturating_add(trailing)
    }

    /// Close any trailing unended pause at `recording_end_ms` (clamped to at
    /// least the pause's start) and return a closed `PauseSpans`.
    pub fn resolved_at(&self, recording_end_ms: u64) -> Result<Self, ManifestError> {
        let Some(open) = self.open_start_ms else {
            return Ok(self.clone());
        };
        let end_ms = recording_end_ms.max(open);
        let mut spans = self.spans.clone();
        spans.push(PauseSpan::new(open, end_ms)?);
        Self::new(spans)
    }

    /// Map a capture-clock timestamp to recorded (pause-free) time: `t` minus
    /// the paused time before `t`. A timestamp inside a pause maps to the
    /// start of that pause on the recorded timeline.
    pub fn compact(&self, capture_ms: u64) -> u64 {
        self.compact_ms(capture_ms)
    }

    pub(crate) fn overlaps_active_range(&self, start_ms: u64, end_ms: u64) -> bool {
        if self.open_start_ms.is_some_and(|open| open < end_ms) {
            return true;
        }
        let idx = self.spans.partition_point(|span| span.end_ms <= start_ms);
        self.spans
            .get(idx)
            .is_some_and(|span| span.start_ms < end_ms)
    }

    pub(crate) fn push_open(
        &mut self,
        at_ms: u64,
        last_checkpoint_end_ms: u64,
    ) -> Result<(), ManifestError> {
        if at_ms > MAX_TAKE_MS {
            return Err(ManifestError::Invalid(format!(
                "pause start exceeds maximum recording duration ({MAX_TAKE_MS} ms)"
            )));
        }
        if self.open_start_ms.is_some() {
            return Err(ManifestError::Invalid(
                "recording is already paused; cannot start another pause".into(),
            ));
        }
        if self.spans.len() >= MAX_PAUSE_SPANS {
            return Err(ManifestError::Invalid(format!(
                "too many pause spans (limit {MAX_PAUSE_SPANS})"
            )));
        }
        if let Some(last_end) = self.last_end_ms() {
            if at_ms < last_end {
                return Err(ManifestError::Invalid(format!(
                    "pause start ({at_ms} ms) precedes prior pause end ({last_end} ms)"
                )));
            }
        }
        if at_ms < last_checkpoint_end_ms {
            return Err(ManifestError::Invalid(format!(
                "pause start ({at_ms} ms) precedes published checkpoint end ({last_checkpoint_end_ms} ms)"
            )));
        }
        self.open_start_ms = Some(at_ms);
        Ok(())
    }

    pub(crate) fn close_open(&mut self, at_ms: u64) -> Result<(), ManifestError> {
        if at_ms > MAX_TAKE_MS {
            return Err(ManifestError::Invalid(format!(
                "pause end exceeds maximum recording duration ({MAX_TAKE_MS} ms)"
            )));
        }
        let Some(start_ms) = self.open_start_ms else {
            return Err(ManifestError::Invalid(
                "pause end without an active pause start".into(),
            ));
        };
        if at_ms < start_ms {
            return Err(ManifestError::Invalid(format!(
                "pause end ({at_ms} ms) precedes pause start ({start_ms} ms)"
            )));
        }
        let duration = at_ms - start_ms;
        let next_total = self
            .total_paused_ms
            .checked_add(duration)
            .filter(|sum| *sum <= MAX_TAKE_MS)
            .ok_or_else(|| {
                ManifestError::Invalid("total paused duration overflows capture limit".into())
            })?;
        self.open_start_ms = None;
        self.total_paused_ms = next_total;
        self.prefix_paused_ms.push(next_total);
        self.spans.push(PauseSpan {
            start_ms,
            end_ms: at_ms,
        });
        Ok(())
    }

    pub(crate) fn compact_ms(&self, capture_ms: u64) -> u64 {
        let clamped = match self.open_start_ms {
            Some(open) if capture_ms > open => open,
            _ => capture_ms,
        };
        let count = self.spans.partition_point(|span| span.start_ms <= clamped);
        if count == 0 {
            return clamped;
        }
        let idx = count - 1;
        let span = self.spans[idx];
        if clamped <= span.end_ms {
            let before = if idx == 0 {
                0
            } else {
                self.prefix_paused_ms[idx - 1]
            };
            span.start_ms - before
        } else {
            clamped - self.prefix_paused_ms[idx]
        }
    }
}

/// Proof from the recorder that an open checkpoint accepted zero pictures and
/// its native writer is closed, paired with the path the encoder actually
/// wrote to (which on macOS and Windows `sequence > 0` differs from
/// `ManifestOwner`'s staging path).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmptyOpenPart<'a> {
    pub accepted_frames: u64,
    pub writer_closed: bool,
    pub encoder_path: &'a std::path::Path,
}

impl ManifestOwner {
    /// Record the start of a pause on the capture clock. Any open checkpoint
    /// must already be published before calling this. Pause entries are only
    /// appended to the `/1` manifest without rewriting earlier lines.
    pub fn pause_start(&mut self, at_ms: u64) -> Result<(), ManifestError> {
        self.ensure_writable()?;
        if self.manifest.receipt.is_some() {
            return Err(ManifestError::Invalid("capture already completed".into()));
        }
        if !self.manifest.openings.is_empty() {
            return Err(ManifestError::Invalid(
                "cannot pause while a checkpoint is open".into(),
            ));
        }
        let last_checkpoint_end = self
            .manifest
            .checkpoints
            .last()
            .map_or(0, |checkpoint| checkpoint.facts.end_ms);
        let mut next_pauses = self.manifest.pauses.clone();
        next_pauses.push_open(at_ms, last_checkpoint_end)?;
        self.append(&Entry::PauseStart {
            at_ms,
            dropped_open_sequence: None,
        })?;
        self.manifest.pauses = next_pauses;
        Ok(())
    }

    /// Drop the single open checkpoint when it holds zero pictures and start a
    /// pause in one durable manifest entry. The next opened segment reuses
    /// `sequence`. A non-empty or still-open checkpoint is never dropped.
    pub fn pause_start_dropping_empty(
        &mut self,
        at_ms: u64,
        sequence: u64,
        open_part: EmptyOpenPart<'_>,
    ) -> Result<(), ManifestError> {
        self.ensure_writable()?;
        if self.manifest.receipt.is_some() {
            return Err(ManifestError::Invalid("capture already completed".into()));
        }
        let [open] = self.manifest.openings.as_slice() else {
            return Err(ManifestError::Invalid(
                "cannot drop open checkpoint: no single open checkpoint exists".into(),
            ));
        };
        if open.sequence != sequence {
            return Err(ManifestError::Invalid(format!(
                "cannot drop open checkpoint: expected sequence {}, got {sequence}",
                open.sequence
            )));
        }
        if at_ms < open.start_ms {
            return Err(ManifestError::Invalid(format!(
                "pause start ({at_ms} ms) precedes open checkpoint start ({} ms)",
                open.start_ms
            )));
        }
        if !open_part.writer_closed {
            return Err(ManifestError::Invalid(
                "cannot drop open checkpoint while its writer is still open".into(),
            ));
        }
        if open_part.accepted_frames != 0 {
            return Err(ManifestError::Invalid(format!(
                "cannot drop non-empty open checkpoint: writer accepted {} frames",
                open_part.accepted_frames
            )));
        }
        let staging_path = self
            .staging
            .as_ref()
            .and_then(crate::staging::PrivateStagingGuard::path)
            .ok_or_else(|| {
                ManifestError::Invalid(
                    "cannot drop open checkpoint without its owned private staging reservation"
                        .into(),
                )
            })?;
        ensure_staging_is_empty(open_part.encoder_path)?;
        ensure_staging_is_empty(&staging_path)?;
        let last_checkpoint_end = self
            .manifest
            .checkpoints
            .last()
            .map_or(0, |checkpoint| checkpoint.facts.end_ms);
        let mut next_pauses = self.manifest.pauses.clone();
        next_pauses.push_open(at_ms, last_checkpoint_end)?;
        self.append(&Entry::PauseStart {
            at_ms,
            dropped_open_sequence: Some(sequence),
        })?;
        self.manifest.openings.clear();
        self.manifest.pauses = next_pauses;
        if let Some(staging) = self.staging.take() {
            let _ = staging.cleanup();
        }
        Ok(())
    }

    /// Record the end of the currently active pause on the capture clock.
    pub fn pause_end(&mut self, at_ms: u64) -> Result<(), ManifestError> {
        self.pause_end_with_settings(at_ms, None)
    }
}

pub(crate) fn ensure_staging_is_empty(path: &std::path::Path) -> Result<(), ManifestError> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(crate::manifest::io(path, source)),
        Ok(meta) => {
            if !meta.file_type().is_file() || meta.file_type().is_symlink() {
                return Err(ManifestError::Invalid(
                    "cannot drop open checkpoint: staging path is not a local regular file".into(),
                ));
            }
            let file = match crate::single_name::open_readonly_nofollow(path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
                    return Err(ManifestError::Invalid(
                        "cannot drop open checkpoint: staging path is a link or not a local regular file"
                            .into(),
                    ));
                }
                Err(source) => return Err(crate::manifest::io(path, source)),
            };
            let open_meta = file
                .metadata()
                .map_err(|source| crate::manifest::io(path, source))?;
            if open_meta.len() > 0 {
                return Err(ManifestError::Invalid(
                    "cannot drop non-empty open checkpoint".into(),
                ));
            }
            Ok(())
        }
    }
}
