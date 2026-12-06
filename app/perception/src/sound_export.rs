//! Sound in a finished export, measured from the exported bytes.
//!
//! The preview and cached source reports cannot establish what the export
//! contains. The native pass needs only ffprobe and FFmpeg, so it still works
//! when the optional captions/perception runtime is absent.

use crate::checks::{waive, FootageProfile, RenderFacts};
use crate::types::SilenceSpan;
use cut_core::{CheckResult, CutError, Edl, Project, TrackKind};
use serde_json::json;
use std::path::Path;

mod sound_level;

const SILENT_FRACTION: f64 = 0.90;
const LEVEL_GATE_DB: i32 = -35;

fn audible_clip_count(project: &Project, edl: &Edl) -> usize {
    edl.segments
        .iter()
        .filter(|s| s.track_kind == TrackKind::Audio && s.asset.is_some())
        .filter(|s| {
            project
                .tracks
                .iter()
                .find(|t| t.id == s.track)
                .is_some_and(|t| project.audio_track_audible(t))
        })
        .count()
}

fn audio_clip_count(edl: &Edl) -> usize {
    edl.segments
        .iter()
        .filter(|s| s.track_kind == TrackKind::Audio && s.asset.is_some())
        .count()
}

/// Union of objective level-silence intervals, clipped to the output duration.
/// `both` in older reports can be a whole Silero no-speech span that merely
/// overlapped one short FFmpeg span, so it cannot prove level silence.
pub(crate) fn level_silence_window_ms(spans: &[SilenceSpan], start_ms: u64, end_ms: u64) -> u64 {
    let mut ranges: Vec<(u64, u64)> = spans
        .iter()
        .filter(|s| s.source.as_deref() == Some("ffmpeg"))
        .filter_map(|s| {
            let start = s.start_ms.max(start_ms).min(end_ms);
            let end = s.end_ms.max(start_ms).min(end_ms);
            (end > start).then_some((start, end))
        })
        .collect();
    ranges.sort_unstable();
    let mut covered = 0u64;
    let mut current: Option<(u64, u64)> = None;
    for (start, end) in ranges {
        match current {
            Some((lo, hi)) if start <= hi => current = Some((lo, hi.max(end))),
            Some((lo, hi)) => {
                covered = covered.saturating_add(hi - lo);
                current = Some((start, end));
            }
            None => current = Some((start, end)),
        }
    }
    if let Some((lo, hi)) = current {
        covered = covered.saturating_add(hi - lo);
    }
    covered
}

pub(crate) fn level_silence_ms(spans: &[SilenceSpan], duration_ms: u64) -> u64 {
    level_silence_window_ms(spans, 0, duration_ms)
}

pub(super) fn sound_result(
    project: &Project,
    edl: &Edl,
    duration_ms: u64,
    audio_stream_count: usize,
    silence_ms: Option<u64>,
    loudness_lufs: Option<f64>,
    streams_measured: bool,
) -> CheckResult {
    let audible = audible_clip_count(project, edl);
    let clips = audio_clip_count(edl);
    let measured = streams_measured && (audio_stream_count == 0 || silence_ms.is_some());
    let fraction = silence_ms.map(|n| n as f64 / duration_ms.max(1) as f64);
    let level_silent = fraction.is_some_and(|v| v >= SILENT_FRACTION);
    let muted_message = cut_media::render::audio_mix_status(project, edl).message;
    let muted_mix = clips > 0 && audible == 0 && audio_stream_count > 0;
    let intentional_silence = muted_mix && level_silent;
    let no_audio_timeline = clips == 0 && audio_stream_count == 0;
    let silent_unexpected_stream = clips == 0 && audio_stream_count > 0 && level_silent;
    let reason = if !streams_measured {
        "The finished file's sound streams were not measured."
    } else if audio_stream_count == 0 && audible > 0 {
        "The timeline has audible sound, but the exported file has no sound stream."
    } else if audio_stream_count == 0 && clips > 0 {
        "All sound tracks are muted or soloed out, but the exported file has no sound stream."
    } else if no_audio_timeline {
        "The timeline has no audio clips, so this export has no sound stream."
    } else if !measured {
        "The exported file's sound level could not be measured."
    } else if silent_unexpected_stream {
        "The timeline has no audio clips; the exported sound stream is silent."
    } else if clips == 0 && audio_stream_count > 0 {
        "The timeline has no audio clips, but the exported file contains audible sound."
    } else if intentional_silence {
        muted_message.as_str()
    } else if muted_mix {
        "All sound tracks are muted or soloed out, but the exported stream contains audible sound."
    } else if level_silent {
        "The exported file's sound is effectively silent."
    } else {
        "The finished export has audible sound."
    };
    let pass = measured
        && (no_audio_timeline
            || silent_unexpected_stream
            || (audio_stream_count > 0
                && (intentional_silence || (clips > 0 && !muted_mix && !level_silent))));
    let mut details = json!({
        "reason": reason,
        "level_gate_db": LEVEL_GATE_DB,
        "silent_fraction_threshold": SILENT_FRACTION,
        "source": "finished_file",
    });
    if !measured {
        details["status"] = json!("unmeasured");
        details["measured"] = json!(false);
    } else if no_audio_timeline {
        details["status"] = json!("not_applicable");
    }
    CheckResult {
        name: "silent_output".into(),
        pass,
        details,
        evidence: json!({
            "measured_file": measured,
            "audio_stream_count": audio_stream_count,
            "audio_clip_count": clips,
            "audible_clip_count": audible,
            "intentional_silence": intentional_silence,
            "duration_ms": duration_ms,
            "level_silence_ms": silence_ms,
            "silent_fraction": fraction,
            "integrated_lufs": loudness_lufs,
            "silence_detector": "ffmpeg.silencedetect",
        }),
    }
}

/// Pure interpretation of already collected output facts. The server replaces
/// this row with a native FFmpeg measurement so the check does not depend on
/// the optional perception runtime being installed.
pub fn sound_in_export(project: &Project, edl: &Edl, facts: &RenderFacts) -> CheckResult {
    let streams_measured = !facts.streams.is_empty();
    let count = facts.streams.iter().filter(|s| s.kind == "audio").count();
    let spans = facts.output_report.as_ref().map(|r| r.silences.as_slice());
    let loudness = facts
        .loudness
        .as_ref()
        .or_else(|| {
            facts
                .output_report
                .as_ref()
                .and_then(|r| r.loudness.as_ref())
        })
        .map(|v| v.integrated_lufs);
    sound_result(
        project,
        edl,
        facts.duration_ms,
        count,
        spans.map(|s| level_silence_ms(s, facts.duration_ms)),
        loudness,
        streams_measured,
    )
}

/// A selected silent-screen profile says that a measured silent STREAM is
/// intentional. It never excuses a missing sound stream or a failed probe.
pub fn apply_sound_profile(mut check: CheckResult, profile: Option<FootageProfile>) -> CheckResult {
    if profile == Some(FootageProfile::SilentScreenDemo)
        && check.evidence["audio_stream_count"].as_u64().unwrap_or(0) > 0
        && check.evidence["audible_clip_count"].as_u64().unwrap_or(0) > 0
        && check.evidence["silent_fraction"].as_f64().unwrap_or(0.0) >= SILENT_FRACTION
        && check.evidence["measured_file"] == true
        && !check.pass
        && check.details.get("status").is_none()
    {
        check = waive(
            check,
            FootageProfile::SilentScreenDemo,
            "a silent screen demo is intentional; the measured sound evidence is preserved",
        );
        check.details["reason"] = json!("The exported screen demo is silent by design.");
    }
    check
}

/// Measure sound on the exported file itself, with no optional Python runtime.
/// The literal input policy prevents special characters in a file name from
/// being interpreted as an FFmpeg pattern or option.
pub fn measure_sound_in_export(
    path: &Path,
    project: &Project,
    edl: &Edl,
) -> Result<CheckResult, CutError> {
    let control = cut_media::ffmpeg::OwnedProcessControl::bounded(
        std::time::Duration::from_secs(30 * 60),
        || false,
    );
    measure_sound_in_export_owned(path, project, edl, &control, "")
}

/// Use the render job's process owner, deadline and cancellation probe for
/// both the stream probe and the FFmpeg level measurement. The render ID
/// identifies any native exit diagnostics in the engine log.
pub fn measure_sound_in_export_owned(
    path: &Path,
    project: &Project,
    edl: &Edl,
    control: &cut_media::ffmpeg::OwnedProcessControl,
    render_id: &str,
) -> Result<CheckResult, CutError> {
    sound_level::measure(
        path,
        project,
        edl,
        control,
        (!render_id.is_empty()).then_some(render_id),
    )
}
