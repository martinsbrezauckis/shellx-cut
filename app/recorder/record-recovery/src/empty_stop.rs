//! Durable removal of a zero-time empty tail at ordinary Stop.

use crate::contract::ManifestError;
use crate::journal::Entry;
use crate::manifest::ManifestOwner;
use crate::pause::{ensure_staging_is_empty, EmptyOpenPart};
use crate::stitch::plan::MAX_TAKE_MS;

impl ManifestOwner {
    /// Discard a closed zero-frame reservation at Stop without recording a
    /// pause or extending the capture clock. A verified checkpoint must already
    /// exist; an empty first take remains recoverable only as interrupted.
    pub fn discard_empty_open_at_stop(
        &mut self,
        sequence: u64,
        at_ms: u64,
        open_part: EmptyOpenPart<'_>,
    ) -> Result<(), ManifestError> {
        self.ensure_writable()?;
        if self.manifest.receipt.is_some() {
            return Err(ManifestError::Invalid("capture already completed".into()));
        }
        let last = self.manifest.checkpoints.last().ok_or_else(|| {
            ManifestError::Invalid(
                "cannot discard an empty first take without a verified checkpoint".into(),
            )
        })?;
        let [open] = self.manifest.openings.as_slice() else {
            return Err(ManifestError::Invalid(
                "cannot discard: no single open checkpoint exists".into(),
            ));
        };
        if open.sequence != sequence || sequence != self.manifest.checkpoints.len() as u64 {
            return Err(ManifestError::Invalid(
                "cannot discard: open checkpoint sequence differs".into(),
            ));
        }
        if at_ms != open.start_ms || at_ms > MAX_TAKE_MS || at_ms < last.facts.end_ms {
            return Err(ManifestError::Invalid(
                "empty Stop must equal the open start after the verified prefix".into(),
            ));
        }
        if self.manifest.pauses.open_start_ms().is_some() {
            return Err(ManifestError::Invalid(
                "cannot discard an open checkpoint while paused".into(),
            ));
        }
        if !open_part.writer_closed {
            return Err(ManifestError::Invalid(
                "cannot discard while the writer is still open".into(),
            ));
        }
        if open_part.accepted_frames != 0 {
            return Err(ManifestError::Invalid(format!(
                "cannot discard an open checkpoint with {} accepted frames",
                open_part.accepted_frames
            )));
        }
        let staging_path = self
            .staging
            .as_ref()
            .and_then(crate::staging::PrivateStagingGuard::path)
            .ok_or_else(|| {
                ManifestError::Invalid(
                    "cannot discard without its owned private staging reservation".into(),
                )
            })?;
        ensure_staging_is_empty(open_part.encoder_path)?;
        ensure_staging_is_empty(&staging_path)?;
        self.append(&Entry::DiscardEmptyOpen { sequence, at_ms })?;
        self.manifest.openings.clear();
        if let Some(staging) = self.staging.take() {
            let _ = staging.cleanup();
        }
        Ok(())
    }
}
