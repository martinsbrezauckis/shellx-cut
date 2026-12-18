//! Publication of closed, private AVFoundation screen checkpoints.

use std::path::Path;

use record_core::Result;
use record_recovery::{Checkpoint, CheckpointFacts};

use super::{error, Checkpoints};

impl Checkpoints {
    /// Publish the closed native file while the next writer can keep capturing.
    /// Stitch and recovery still require the independently decoded frame count.
    pub(crate) fn publish_without_decode(
        &mut self,
        sequence: u64,
        staging: &Path,
        facts: CheckpointFacts,
    ) -> Result<Checkpoint> {
        let ffprobe = std::env::var("SHELLX_RECORD_FFPROBE").unwrap_or_else(|_| "ffprobe".into());
        if !record_recovery::is_plain_regular_file(staging).map_err(|e| error(&e.to_string()))? {
            return Err(error(
                "native checkpoint result is not a local regular file",
            ));
        }
        let media = record_recovery::probe_macos_checkpoint(&ffprobe, staging)
            .map_err(|e| error(&e.to_string()))?;
        self.owner
            .publish(sequence, staging, facts, media)
            .map_err(|e| error(&e.to_string()))
    }
}
