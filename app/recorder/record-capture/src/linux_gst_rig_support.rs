//! Measuring helpers of the native Linux capture rigs: what the stitched file
//! covers before normalization, and where a flash in the picture and a tick in
//! the sound fall on the take's clock.

use std::path::Path;
use std::process::Command;

/// Frame-time facts of the stitched `raw.mp4`, measured BEFORE normalization
/// (the normalizer pads or cuts a take to its end, so it can hide a short file).
#[derive(Debug, Clone)]
pub(crate) struct RawCoverage {
    pub(crate) duration_ms: u64,
    pub(crate) first_pts_ms: u64,
    pub(crate) last_pts_ms: u64,
    pub(crate) max_gap_ms: u64,
}

/// Presentation times (ms) of every video packet of `path`.
pub(crate) fn packet_times_ms(path: &Path) -> Vec<u64> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pts_time",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .expect("ffprobe must list the packets");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut times: Vec<u64> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().trim_end_matches(',').parse::<f64>().ok())
        .map(|secs| (secs * 1000.0).round() as u64)
        .collect();
    times.sort_unstable();
    times
}

pub(crate) fn raw_coverage(path: &Path, duration_ms: u64) -> RawCoverage {
    let times = packet_times_ms(path);
    assert!(!times.is_empty(), "stitched file has no video packets");
    let max_gap_ms = times.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
    RawCoverage {
        duration_ms,
        first_pts_ms: times[0],
        last_pts_ms: *times.last().unwrap(),
        max_gap_ms,
    }
}

/// Times (ms) at which the picture's average luma jumps (more than 60 on the
/// 8-bit scale, where black is 16 and white 235): the black/white flashes of
/// the alignment rig.
pub(crate) fn flash_edges_ms(path: &Path) -> Vec<u64> {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg(format!("movie={},signalstats", path.display()))
        .args([
            "-show_entries",
            "frame=pts_time:frame_tags=lavfi.signalstats.YAVG",
            "-of",
            "csv=p=0",
        ])
        .output()
        .expect("ffprobe must measure luma");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut previous: Option<f64> = None;
    let mut edges = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut cols = line.split(',');
        let (Some(pts), Some(yavg)) = (cols.next(), cols.next()) else {
            continue;
        };
        let (Ok(pts), Ok(yavg)) = (pts.trim().parse::<f64>(), yavg.trim().parse::<f64>()) else {
            continue;
        };
        if previous.is_some_and(|before| (yavg - before).abs() > 60.0) {
            edges.push((pts * 1000.0).round() as u64);
        }
        previous = Some(yavg);
    }
    edges
}

/// Times (ms from the first sample) of the clicks written at `expected_ms`: the
/// first sample above the threshold within `window_ms` of each expected click.
pub(crate) fn click_onsets_ms(path: &Path, expected_ms: &[u64], window_ms: u64) -> Vec<u64> {
    let mut reader = hound::WavReader::open(path).expect("mic.wav must be a readable wav");
    let spec = reader.spec();
    let rate = u64::from(spec.sample_rate);
    let channels = usize::from(spec.channels);
    let mono: Vec<i32> = reader
        .samples::<i16>()
        .map(|s| i32::from(s.unwrap()))
        .step_by(channels)
        .collect();
    expected_ms
        .iter()
        .filter_map(|expected| {
            let from = (expected.saturating_sub(window_ms) * rate / 1000) as usize;
            let to = (((expected + window_ms) * rate / 1000) as usize).min(mono.len());
            let offset = mono.get(from..to)?.iter().position(|v| v.abs() > 3000)?;
            Some((from + offset) as u64 * 1000 / rate)
        })
        .collect()
}
