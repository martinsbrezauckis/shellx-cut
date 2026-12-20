use crate::types::{PerceptionReport, VideoSpan};
use cut_core::EdlSegment;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Count the union of measured source spans inside the part of a clip in use.
pub(super) fn covered_source_ms<'a>(
    spans: impl IntoIterator<Item = &'a VideoSpan>,
    src_in: u64,
    src_out: u64,
) -> u64 {
    let mut ranges: Vec<(u64, u64)> = spans
        .into_iter()
        .filter_map(|span| {
            let start = span.start_ms.max(src_in);
            let end = span.end_ms.min(src_out);
            (start < end).then_some((start, end))
        })
        .collect();
    ranges.sort_unstable();
    let (mut total, mut active) = (0_u64, None::<(u64, u64)>);
    for (start, end) in ranges {
        match active {
            Some((begin, previous_end)) if start <= previous_end => {
                active = Some((begin, previous_end.max(end)));
            }
            Some((begin, previous_end)) => {
                total += previous_end - begin;
                active = Some((start, end));
            }
            None => active = Some((start, end)),
        }
    }
    total + active.map_or(0, |(start, end)| end - start)
}

pub(super) fn source_cut_count(
    shots: &[&EdlSegment],
    reports: &BTreeMap<String, PerceptionReport>,
) -> usize {
    // Scene detections are source-time facts. Count only cuts strictly
    // inside each used source window, once per appearance on the base
    // video track. A trim boundary contributes no internal cut.
    shots
        .iter()
        .map(|segment| {
            let (Some(asset), Some(src_in), Some(src_out)) = (
                segment.asset.as_deref(),
                segment.src_in_ms,
                segment.src_out_ms,
            ) else {
                return 0;
            };
            reports.get(asset).map_or(0, |report| {
                report
                    .scenes
                    .iter()
                    .filter(|cut| src_in < cut.at_ms && cut.at_ms < src_out)
                    .map(|cut| cut.at_ms)
                    .collect::<BTreeSet<_>>()
                    .len()
            })
        })
        .sum()
}

/// Tunable thresholds for [`super::pregate`]. Every value is defaulted + documented and
/// overridable per call (mirrors [`super::CaptionQcOpts`]) so a deliberately-unusual
/// timeline can relax/tighten the gate instead of fighting a hard-coded rule.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PregateOpts {
    /// empty_tail: a black VIDEO tail LONGER than this many ms past the last
    /// video clip is flagged. Sub-frame rounding below this is ignored (≈3
    /// frames @30fps); a real "plays into black" tail is seconds, not frames.
    pub empty_tail_tolerance_ms: u64,
    /// black_or_frozen: unique black or frozen SOURCE ms a single clip may show
    /// before it is flagged. The sidecar only emits spans over its own
    /// blackdetect/freezedetect minimums, so every reported span is already
    /// real; this only suppresses an incidental sub-second dip.
    pub black_frozen_min_ms: u64,
    /// slideshow_risk: only evaluated for timelines at least this long — a 3 s
    /// bumper that is one static shot is not a "slideshow".
    pub slideshow_min_duration_ms: u64,
    /// slideshow_risk: cuts-per-minute AT OR BELOW this on a long timeline reads
    /// as a slideshow (the failure). 4 cpm = a cut every 15 s.
    pub slideshow_min_cpm: f64,
    /// silent_output: audio-bearing clips that are silent for AT LEAST this
    /// fraction of their measured timeline coverage flag a likely-silent render.
    pub silent_fraction: f64,
}

impl Default for PregateOpts {
    fn default() -> Self {
        Self {
            empty_tail_tolerance_ms: 100,
            black_frozen_min_ms: 500,
            slideshow_min_duration_ms: 20_000,
            slideshow_min_cpm: 4.0,
            silent_fraction: 0.90,
        }
    }
}
