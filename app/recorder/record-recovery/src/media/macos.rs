//! The macOS screen writer stores one picture per packet, including packets
//! an MP4 edit marks for discard outside its presentation interval.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use cut_media::ffmpeg::{push_ffprobe_literal_input, run_owned_command, OwnedProcessControl};

use crate::{ManifestError, MediaFacts};

#[cfg(test)]
mod tests;

/// Read a closed native screen checkpoint without decoding it during capture.
pub fn probe_macos_checkpoint(ffprobe: &str, path: &Path) -> Result<MediaFacts, ManifestError> {
    let mut media = super::probe_own_output(ffprobe, path)?;
    if media.has_audio {
        return Err(ManifestError::Invalid(
            "native checkpoint unexpectedly carries audio".into(),
        ));
    }
    let counts = packet_counts(ffprobe, path)?;
    if counts.total != media.decoded_video_frames || counts.displayed == 0 {
        return Err(invalid());
    }
    media.decoded_video_frames = counts.displayed;
    Ok(media)
}

struct PacketCounts {
    total: u64,
    displayed: u64,
}

fn invalid() -> ManifestError {
    ManifestError::Invalid("could not count frames in the native video checkpoint".into())
}

fn packet_counts(ffprobe: &str, path: &Path) -> Result<PacketCounts, ManifestError> {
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
    .map_err(|cause| ManifestError::Invalid(cause.to_string()))?;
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
    Ok(PacketCounts { total, displayed })
}

/// The affected no-decode publication omitted colour (and hence platform).
/// The macOS owner format is a compatibility hint, never a trust decision.
/// The journal and the original file may both have come from a sender.
pub(crate) fn matches_legacy(
    recovery: Option<&crate::CaptureStart>,
    ffprobe: &str,
    snapshot: &Path,
    expected: &MediaFacts,
    actual: &MediaFacts,
) -> Result<bool, ManifestError> {
    if actual.decoded_video_frames.checked_add(1) != Some(expected.decoded_video_frames)
        || expected.color.is_some()
        || expected.has_audio
        || expected.codec_name.as_deref() != Some("h264")
        || !recovery.is_some_and(|start| macos_owner(&start.owner_identity))
    {
        return Ok(false);
    }
    // Reconstruct exactly what the old packet probe would have published.
    // Even a missing dimension or rate must agree with the snapshot.
    let mut indexed = actual.clone();
    indexed.color = None;
    indexed.decoded_video_frames = expected.decoded_video_frames;
    if &indexed != expected {
        return Ok(false);
    }
    let counts = packet_counts(ffprobe, snapshot)?;
    Ok(counts.total == expected.decoded_video_frames
        && counts.displayed == actual.decoded_video_frames)
}

// macos_owner::owner_probe joins sysctl kern.boottime and ps lstart with ':'.
// Neither a bare timestamp nor an unavailable owner identifies a Mac capture.
fn macos_owner(identity: &str) -> bool {
    let Some((sec, rest)) = identity
        .strip_prefix("{ sec = ")
        .and_then(|s| s.split_once(", usec = "))
    else {
        return false;
    };
    let Some((usec, dates)) = rest.split_once(" } ") else {
        return false;
    };
    // Each date itself contains two colons in the time of day.
    let Some((separator, _)) = dates.match_indices(':').nth(2) else {
        return false;
    };
    let (boot, started) = dates.split_at(separator);
    sec.parse::<u64>().is_ok_and(|s| s > 0)
        && usec.parse::<u32>().is_ok_and(|us| us < 1_000_000)
        && valid_date(boot)
        && valid_date(&started[1..])
}

fn valid_date(value: &str) -> bool {
    let fields = value.split_ascii_whitespace().take(6).collect::<Vec<_>>();
    let [day, month, date, time, year] = fields.as_slice() else {
        return false;
    };
    let mut clock = time.split(':');
    day.chars().all(char::is_alphabetic)
        && month.chars().all(char::is_alphabetic)
        && date.parse::<u8>().is_ok_and(|n| (1..=31).contains(&n))
        && [24, 60, 60].into_iter().all(|bound| {
            clock
                .next()
                .is_some_and(|p| p.len() == 2 && p.parse::<u8>().is_ok_and(|n| n < bound))
        })
        && clock.next().is_none()
        && year.len() == 4
        && year.parse::<u16>().is_ok()
}
