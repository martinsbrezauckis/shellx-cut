use super::{fps_str, secs, video_setpts};

/// The trim/setpts/tpad pieces for ONE video segment, accounting for edit.freeze.
/// Returns `(trim_start_s, trim_end_s, setpts, tpad_suffix)`:
/// - FROZEN clip → a single source frame at Tf (offset `at_ms` into
///   [src_in,src_out), clamped to the last frame) + `tpad=stop_mode=clone` cloning
///   it to the slot's frame count (a held frame has no speed).
/// - normal clip → `(secs(src_in), secs(src_out), video_setpts(speed), "")`.
/// The caller emits `trim=start={s}:end={e},{setpts}{tpad}...`, so freeze stays a
/// pure source-space splice (crop/conform/grade/effects follow as usual).
pub(super) fn freeze_chain(
    freeze: Option<&cut_core::ClipFreeze>,
    speed: f64,
    src_in: u64,
    src_out: u64,
    seg_dur: u64,
    fps: f64,
) -> (String, String, String, String) {
    match freeze {
        Some(fz) => {
            // Sample the frame on screen at the requested source time. Trimming
            // a project-frame-wide interval can miss every source frame (e.g.
            // 3.967..4.000 at 30 fps) or keep several when the rates differ.
            // Keep the clip bounds, shift the sample point to zero in AVTB
            // (microseconds), then round each PTS up so the last frame at or
            // before zero wins. Allow half a millisecond like frame_window.
            let at = src_in
                .saturating_add(fz.at_ms)
                .min(src_out.saturating_sub(1));
            let sample_us = at.saturating_mul(1000).saturating_add(500);
            let nf = ((seg_dur as f64 / 1000.0) * fps).round().max(1.0) as i64;
            (
                secs(src_in),
                secs(src_out),
                format!(
                    "settb=AVTB,setpts=PTS-{sample_us},fps={}:start_time=0:round=up:eof_action=pass,trim=end_frame=1",
                    fps_str(fps)
                ),
                format!(",tpad=stop_mode=clone:stop={}", nf - 1),
            )
        }
        None => (
            secs(src_in),
            secs(src_out),
            video_setpts(speed),
            String::new(),
        ),
    }
}
