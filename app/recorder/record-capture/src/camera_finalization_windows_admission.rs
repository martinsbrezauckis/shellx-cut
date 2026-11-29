//! Windows-only preview/record admission and bounded refusal diagnostics.

use record_core::Result;

use super::{clock, finalization_error, timescale};

#[derive(Debug)]
pub(super) struct MeasuredMp4 {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fps_num: u32,
    pub(super) fps_den: u32,
    pub(super) frame_count: u64,
    pub(super) duration_hns: i64,
    pub(super) duration_ticks: Option<u64>,
    pub(super) final_pts_duration_ticks: Option<u64>,
    pub(super) reader_subtype: Option<windows::core::GUID>,
    pub(super) edges: DecodedTimingEdges,
}

/// Bounded text evidence survives in the existing failure log even though the
/// unsealed camera leaf is discarded. These are reader-order PTS/duration pairs
/// in 100-nanosecond units, not picture identities or proof of a tail omission.
#[derive(Debug, Default)]
pub(super) struct DecodedTimingEdges {
    first: Option<(i64, i64)>,
    penultimate: Option<(i64, i64)>,
    last: Option<(i64, i64)>,
}

impl DecodedTimingEdges {
    pub(super) fn observe(&mut self, pts_hns: i64, duration_hns: i64) {
        let sample = (pts_hns, duration_hns);
        self.first.get_or_insert(sample);
        self.penultimate = self.last.replace(sample);
    }
}

pub(super) fn verify_native_span(
    measured: &MeasuredMp4,
    expected_duration_hns: i64,
    expected_frame_count: u64,
    track: &timescale::VideoTrackTiming,
) -> Result<Option<String>> {
    let timescale = track.timescale;
    // Preview observations are not record-sink write acknowledgments. Permit
    // only the bounded count difference; track reconciliation and the native
    // span remain independent hard requirements. No tail-loss claim is made.
    let count_matches = measured.frame_count == expected_frame_count;
    let count_limit = (expected_frame_count / 200).max(1);
    let count_difference = measured.frame_count.abs_diff(expected_frame_count);
    let count_within_bound =
        expected_frame_count != 0 && measured.frame_count != 0 && count_difference <= count_limit;
    let span_matches = measured.duration_hns == expected_duration_hns
        || measured
            .duration_ticks
            .is_some_and(|ticks| clock::span_matches(expected_duration_hns, ticks, timescale));
    if !count_within_bound || !span_matches {
        return Err(finalization_error(
            "finalize Windows camera output",
            &format!(
                "decoded final-file sample-end span differs from the accepted native 100-nanosecond span; expected_hns={expected_duration_hns}; measured_hns={}; expected_frames={expected_frame_count}; decoded_frames={}; track_timescale={timescale}; fps={}/{}; count_matches={count_matches}; count_difference={count_difference}; count_limit={count_limit}; span_matches={span_matches}; {}",
                measured.duration_hns, measured.frame_count, measured.fps_num, measured.fps_den,
                timing_diagnostics(measured, track)
            ),
        ));
    }
    Ok(preview_count_note(
        expected_frame_count,
        measured.frame_count,
    ))
}

fn preview_count_note(preview: u64, saved: u64) -> Option<String> {
    let difference = preview.abs_diff(saved);
    if difference == 0 {
        return None;
    }
    let pictures = if difference == 1 {
        "picture"
    } else {
        "pictures"
    };
    let direction = if saved < preview { "fewer" } else { "more" };
    Some(format!(
        "The camera file holds {difference} {pictures} {direction} than the camera delivered to the preview; its timing is unchanged."
    ))
}

pub(super) fn timing_diagnostics(
    measured: &MeasuredMp4,
    track: &timescale::VideoTrackTiming,
) -> String {
    format!(
        "counter=preview_callback; stts_samples={}; stts_ticks={}; last_stts_delta={}; has_ctts={}; has_elst={}; sample_span_ticks={:?}; final_pts_duration_ticks={:?}; reader_subtype={:?}; reader_edges_hns={:?}",
        track.stts_samples, track.stts_total_ticks, track.last_stts_delta,
        track.has_ctts, track.has_elst, measured.duration_ticks,
        measured.final_pts_duration_ticks, measured.reader_subtype, measured.edges
    )
}
