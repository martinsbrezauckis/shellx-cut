//! Bounded, owned media verification used before publication and before recovery.

use std::path::Path;
use std::process::{Command, ExitStatus};
use std::time::Duration;

use cut_media::ffmpeg::{run_owned_command, OwnedProcessControl};
use cut_media::video_color::PROBE_FIELDS;
use record_core::FrameRate;
use serde::Deserialize;

use crate::color::stream_color;
use crate::{ManifestError, MediaFacts};

pub(crate) mod macos;

const MEDIA_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_PROBE_BYTES: u64 = 1024 * 1024;

#[derive(Deserialize)]
struct Probe {
    format: ProbeFormat,
    streams: Vec<ProbeStream>,
}
#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
}
#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    nb_read_frames: Option<String>,
    nb_read_packets: Option<String>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
}

/// Probe container facts, then decode the video stream once, counting the
/// decoded frames in that same pass. (Counting with `ffprobe -count_frames`
/// was a second, single-threaded full decode: 3.6 s of the 5.3 s that a 15 s
/// 1080p Windows checkpoint took to verify, while the recording waited.)
/// Every helper owns its process tree and drains capped output concurrently, so
/// verbose output cannot hold pipes open or outlive this recovery operation.
pub fn verify_media(ffmpeg: &str, ffprobe: &str, path: &Path) -> Result<MediaFacts, ManifestError> {
    verify_checkpoint_media(ffmpeg, ffprobe, path)?.ok_or_else(|| {
        ManifestError::Invalid("checkpoint media did not meet the playable video contract".into())
    })
}

/// Distinguish evidence that a completed file is malformed from a verification
/// outage. Recovery may quarantine only `Ok(None)`: a missing tool, a timeout,
/// a failed probe, or unparseable tool output must leave every candidate and
/// receipt untouched for a later retry.
pub(crate) fn verify_checkpoint_media(
    ffmpeg: &str,
    ffprobe: &str,
    path: &Path,
) -> Result<Option<MediaFacts>, ManifestError> {
    let mut probe = Command::new(ffprobe);
    // The colour fields are part of this mandatory probe, so a later stitch
    // needs no second one to know how to read the picture.
    probe
        .args(["-v", "error", "-show_entries"])
        .arg(format!(
            "format=duration:stream=codec_type,codec_name,avg_frame_rate,r_frame_rate,{PROBE_FIELDS}"
        ))
        .args(["-of", "json"]);
    cut_media::ffmpeg::push_ffprobe_literal_input(&mut probe, path);
    let probe = bounded_output(&mut probe, "probe checkpoint media")?;
    let status = probe.status;
    let bytes = probe.stdout;
    if !status.success() || u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PROBE_BYTES {
        return Err(ManifestError::Invalid(
            "ffprobe verification was unavailable or did not produce bounded media facts".into(),
        ));
    }
    let mut decode = Command::new(ffmpeg);
    decode.args(["-v", "error", "-nostats"]);
    cut_media::ffmpeg::push_ffmpeg_literal_input(&mut decode, path).map_err(|cause| {
        ManifestError::Invalid(format!(
            "cannot safely read checkpoint media: {cause}; use a readable checkpoint and retry recovery"
        ))
    })?;
    decode
        // Passthrough: every decoded frame is counted once, none duplicated
        // or dropped to fit a rate.
        .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-f", "null"])
        .args(["-progress", "pipe:1", "-"]);
    let decoded = bounded_output(&mut decode, "decode checkpoint video")?;
    if !decoded.status.success() {
        return Ok(None);
    }
    let Some(frames) = last_progress_frame(&decoded.stdout) else {
        return Ok(None);
    };
    let Some(mut media) = facts_from_ffprobe(&bytes, Some(frames))? else {
        return Ok(None);
    };
    media.color = Some(Box::new(stream_color(&bytes)?));
    let has_audio = media.has_audio;
    if has_audio {
        let mut audio = Command::new(ffmpeg);
        audio.args(["-v", "error"]);
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut audio, path).map_err(|cause| {
            ManifestError::Invalid(format!(
                "cannot safely read checkpoint audio: {cause}; use a readable checkpoint and retry recovery"
            ))
        })?;
        audio.args(["-map", "0:a:0", "-f", "null", "-"]);
        if !bounded_status(&mut audio, "decode checkpoint audio")?.success() {
            return Ok(None);
        }
    }
    Ok(Some(media))
}

/// Container facts of a file this recorder has just written itself (a CFR
/// stitch part or the concatenated take), counted from packets without a
/// second full decode. Every H.264 packet here is one frame: these files come
/// from one encoder run with no packet dropping. Checkpoints written by a
/// native capture encoder still go through [`verify_media`].
pub fn probe_own_output(ffprobe: &str, path: &Path) -> Result<MediaFacts, ManifestError> {
    let mut probe = Command::new(ffprobe);
    probe.args([
        "-v",
        "error",
        "-count_packets",
        "-show_entries",
        "format=duration:stream=codec_type,codec_name,width,height,nb_read_packets,avg_frame_rate,r_frame_rate",
        "-of",
        "json",
    ]);
    cut_media::ffmpeg::push_ffprobe_literal_input(&mut probe, path);
    let probe = bounded_output(&mut probe, "probe written stitch media")?;
    if !probe.status.success()
        || u64::try_from(probe.stdout.len()).unwrap_or(u64::MAX) > MAX_PROBE_BYTES
    {
        return Err(ManifestError::Invalid(
            "ffprobe could not read the stitched media it just wrote".into(),
        ));
    }
    facts_from_ffprobe(&probe.stdout, None)?.ok_or_else(|| {
        ManifestError::Invalid("the stitched media has no playable video stream".into())
    })
}

/// The last `frame=` count that `ffmpeg -progress` reported.
fn last_progress_frame(stdout: &[u8]) -> Option<u64> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("frame="))
        .filter_map(|count| count.trim().parse::<u64>().ok())
        .next_back()
}

/// `decoded_frames` replaces the probe's own frame or packet count when the
/// frames were counted by a decode.
fn facts_from_ffprobe(
    bytes: &[u8],
    decoded_frames: Option<u64>,
) -> Result<Option<MediaFacts>, ManifestError> {
    let probe: Probe = serde_json::from_slice(bytes)?;
    let Some(duration_ms) = probe
        .format
        .duration
        .as_deref()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .and_then(|value| u64::try_from((value * 1000.0).round() as u128).ok())
    else {
        return Ok(None);
    };
    let Some(video) = probe
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("video"))
    else {
        return Ok(None);
    };
    let Some(decoded_video_frames) = decoded_frames
        .or_else(|| {
            video
                .nb_read_frames
                .as_deref()
                .or(video.nb_read_packets.as_deref())
                .and_then(|value| value.parse::<u64>().ok())
        })
        .filter(|frames| *frames > 0)
    else {
        return Ok(None);
    };
    let has_audio = probe
        .streams
        .iter()
        .any(|stream| stream.codec_type.as_deref() == Some("audio"));
    Ok(Some(MediaFacts {
        duration_ms,
        decoded_video_frames,
        has_audio,
        width: video.width.filter(|width| *width > 0),
        height: video.height.filter(|height| *height > 0),
        codec_name: video
            .codec_name
            .as_deref()
            .map(str::trim)
            .filter(|codec| !codec.is_empty())
            .map(str::to_owned),
        avg_frame_rate: video
            .avg_frame_rate
            .as_deref()
            .and_then(FrameRate::from_ffprobe),
        r_frame_rate: video
            .r_frame_rate
            .as_deref()
            .and_then(FrameRate::from_ffprobe),
        color: None,
    }))
}

pub(crate) fn bounded_status(
    command: &mut Command,
    context: &str,
) -> Result<ExitStatus, ManifestError> {
    Ok(bounded_output(command, context)?.status)
}

/// As [`bounded_status`], for a command whose work grows with the media it
/// writes (a CFR stitch part): the caller derives the bound from that length.
pub(crate) fn bounded_status_within(
    command: &mut Command,
    context: &str,
    timeout: Duration,
) -> Result<ExitStatus, ManifestError> {
    let control = OwnedProcessControl::bounded(timeout.max(MEDIA_TIMEOUT), || false);
    run_owned_command(command, &control, context)
        .map(|output| output.status)
        .map_err(|error| ManifestError::Invalid(format!("{context}: {error}")))
}

fn bounded_output(
    command: &mut Command,
    context: &str,
) -> Result<std::process::Output, ManifestError> {
    let control = OwnedProcessControl::bounded(MEDIA_TIMEOUT, || false);
    run_owned_command(command, &control, context)
        .map_err(|error| ManifestError::Invalid(format!("{context}: {error}")))
}

pub(crate) fn matches_expected(expected: &MediaFacts, actual: &MediaFacts) -> bool {
    expected.decoded_video_frames == actual.decoded_video_frames
        && expected.has_audio == actual.has_audio
        && expected.duration_ms.abs_diff(actual.duration_ms) <= 20
        && expected
            .width
            .is_none_or(|width| actual.width == Some(width))
        && expected
            .height
            .is_none_or(|height| actual.height == Some(height))
        && expected
            .codec_name
            .as_ref()
            .is_none_or(|codec| actual.codec_name.as_ref() == Some(codec))
        && expected
            .avg_frame_rate
            .is_none_or(|rate| actual.avg_frame_rate == Some(rate))
        && expected
            .r_frame_rate
            .is_none_or(|rate| actual.r_frame_rate == Some(rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_keeps_exact_rates_and_rejects_zero_over_zero() {
        let media = facts_from_ffprobe(
            br#"{"format":{"duration":"10.010"},"streams":[{"codec_type":"video","codec_name":"h264","width":1920,"height":1080,"nb_read_frames":"300","avg_frame_rate":"30000/1001","r_frame_rate":"30/1"}]}"#,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(media.avg_frame_rate, FrameRate::from_ffprobe("30000/1001"));
        assert_eq!(media.r_frame_rate, FrameRate::from_ffprobe("30/1"));
        assert_eq!(media.probed_cadence().decoded_video_frames, Some(300));
        assert_eq!(media.width, Some(1920));
        assert_eq!(media.height, Some(1080));
        assert_eq!(media.codec_name.as_deref(), Some("h264"));

        let invalid = facts_from_ffprobe(
            br#"{"format":{"duration":"1"},"streams":[{"codec_type":"video","nb_read_frames":"1","avg_frame_rate":"0/0","r_frame_rate":"0/0"}]}"#,
            None,
        )
        .unwrap()
        .unwrap();
        assert!(invalid.avg_frame_rate.is_none());
        assert!(invalid.r_frame_rate.is_none());
    }

    #[test]
    fn the_decoded_frame_count_is_the_last_progress_report() {
        let progress = b"frame=120\nfps=0.0\nprogress=continue\nframe=806\nfps=490\nprogress=end\n";
        assert_eq!(last_progress_frame(progress), Some(806));
        assert_eq!(last_progress_frame(b"progress=end\n"), None);
        let probe = br#"{"format":{"duration":"14.583"},"streams":[{"codec_type":"video","codec_name":"hevc","width":1920,"height":1080,"avg_frame_rate":"30/1","r_frame_rate":"60/1"}]}"#;
        assert_eq!(
            facts_from_ffprobe(probe, Some(806))
                .unwrap()
                .unwrap()
                .decoded_video_frames,
            806
        );
        // Nothing decoded: not a playable checkpoint.
        assert!(facts_from_ffprobe(probe, Some(0)).unwrap().is_none());
    }

    #[test]
    fn legacy_media_facts_json_defaults_rate_evidence_to_absent() {
        let facts: MediaFacts = serde_json::from_str(
            r#"{"duration_ms":100,"decoded_video_frames":3,"has_audio":false}"#,
        )
        .unwrap();
        assert!(facts.avg_frame_rate.is_none());
        assert!(facts.r_frame_rate.is_none());
        assert!(facts.width.is_none());
        assert!(facts.height.is_none());
        assert!(facts.codec_name.is_none());
    }
}
