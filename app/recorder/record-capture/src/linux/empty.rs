//! Close an empty screen reservation without losing the previous picture.

use super::pause::{millis, Command};
use crate::checkpoint::Checkpoints;
use crate::cursor_correlation::CaptureSegment;
use crate::linux_runtime::cap_err;
use record_core::Result;
use std::path::Path;
use std::time::Instant;

pub(super) struct EmptyScreen<'a> {
    pub sequence: u64,
    pub staging: &'a Path,
    pub encoder_path: &'a Path,
    pub origin: Instant,
    pub end_ms: u64,
    pub prior_end_ms: u64,
    pub pause: Option<Command>,
    pub stopped: bool,
    pub has_prefix: bool,
}

pub(super) fn seal(
    owner: &mut Checkpoints,
    empty: EmptyScreen<'_>,
) -> Result<Option<CaptureSegment>> {
    let start_ms = empty.prior_end_ms.max(
        owner
            .pause_spans()
            .spans()
            .last()
            .map_or(0, |span| span.end_ms),
    );
    let proof = record_recovery::EmptyOpenPart {
        encoder_path: empty.encoder_path,
        writer_closed: true,
        accepted_frames: 0,
    };
    if let Some(command) = empty.pause {
        // A Pause can land after the preceding part was durably published. Its
        // remaining active gap still holds the last real image before pausing.
        if empty.has_prefix && empty.end_ms > start_ms {
            held(owner, &empty, start_ms)?;
            owner.pause_start(millis(empty.origin, command.at))?;
            return Ok(Some(CaptureSegment {
                start_ms,
                end_ms: empty.end_ms,
            }));
        }
        return owner
            .pause_start_dropping_empty(millis(empty.origin, command.at), empty.sequence, proof)
            .map(|_| None);
    }
    if !empty.stopped || !empty.has_prefix {
        return Err(cap_err(
            "capture screen",
            "The screen supplied no picture. Stop and start a new recording.",
        ));
    }
    if empty.end_ms > start_ms {
        // Stop immediately after a rollover: the already recorded last picture
        // covers the active gap, without inventing a user pause in an ordinary take.
        held(owner, &empty, start_ms)?;
        Ok(Some(CaptureSegment {
            start_ms,
            end_ms: empty.end_ms,
        }))
    } else {
        // This is a Stop fact, never a fabricated user Pause. P0 atomically
        // discards only this proven empty opening and retains the prior prefix.
        owner
            .discard_empty_open_at_stop(empty.sequence, empty.end_ms, proof)
            .map(|_| None)
    }
}

fn held(owner: &mut Checkpoints, empty: &EmptyScreen<'_>, start_ms: u64) -> Result<()> {
    owner.publish_held_frame(
        empty.sequence,
        empty.staging,
        record_recovery::CheckpointFacts {
            start_ms,
            end_ms: empty.end_ms,
            event_offset_ms: start_ms,
            audio_offset_ms: None,
        },
    )?;
    Ok(())
}
