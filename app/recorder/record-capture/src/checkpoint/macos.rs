//! Publication of closed, private AVFoundation screen checkpoints.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use cut_media::ffmpeg::{push_ffprobe_literal_input, run_owned_command, OwnedProcessControl};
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
        let mut media = record_recovery::probe_media_without_decode(&ffprobe, staging)
            .map_err(|e| error(&e.to_string()))?;
        if media.has_audio {
            return Err(error("native checkpoint unexpectedly carries audio"));
        }
        media.decoded_video_frames =
            count_displayed_frames(&ffprobe, staging, media.decoded_video_frames)?;
        self.owner
            .publish(sequence, staging, facts, media)
            .map_err(|e| error(&e.to_string()))
    }
}

fn count_displayed_frames(ffprobe: &str, path: &Path, indexed_packets: u64) -> Result<u64> {
    const OUTPUT_CAP: usize = 512 * 1024;
    let mut command = Command::new(ffprobe);
    // Select all video streams so a second stream is rejected even when it
    // contains no packets. A native screen checkpoint has one H.264 stream.
    command.args([
        "-v",
        "error",
        "-select_streams",
        "v",
        "-show_entries",
        "packet=flags:stream=index",
        "-of",
        "compact",
    ]);
    push_ffprobe_literal_input(&mut command, path);
    let control =
        OwnedProcessControl::bounded(Duration::from_secs(60), || false).with_output_cap(OUTPUT_CAP);
    let output = run_owned_command(
        &mut command,
        &control,
        "probe native checkpoint packet flags",
    )
    .map_err(|cause| error(&cause.to_string()))?;
    let invalid = || error("could not count frames in the native video checkpoint");
    if !output.status.success() || !output.stderr.is_empty() || output.stdout.len() >= OUTPUT_CAP {
        return Err(invalid());
    }
    let stdout = std::str::from_utf8(&output.stdout).map_err(|_| invalid())?;
    let mut lines = stdout.lines();
    lines
        .next_back()
        .and_then(|line| line.strip_prefix("stream|index="))
        .and_then(|index| index.parse::<u32>().ok())
        .ok_or_else(invalid)?;

    let mut total = 0;
    let mut displayed = 0;
    for line in lines {
        // AVFoundation writes one picture per packet, but the MP4 edit list
        // can mark a packet for discard outside its presentation interval.
        let flags = line
            .strip_prefix("packet|flags=")
            .filter(|value| {
                !value.is_empty() && value.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
            })
            .ok_or_else(invalid)?;
        total += 1;
        displayed += u64::from(!flags.contains('D'));
    }
    if total != indexed_packets || displayed == 0 {
        return Err(invalid());
    }
    Ok(displayed)
}
