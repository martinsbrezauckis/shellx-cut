//! Native rigs that measure what the continuous Linux capture promises.
//!
//! - `picture_and_sound_stay_within_80_ms_across_fragment_boundaries`: a flash
//!   in the picture and a click in the sound are triggered at the same instants
//!   of the take's clock, before and after the 15 s and 30 s fragment
//!   boundaries; the take-clock time of each flash, read from the stitched file
//!   (the first frame's time plus the frame's time in the file), is compared
//!   with the take-clock time of its click, read from the wav.
//! - `a_sparse_source_still_closes_fragments_and_covers_the_take`: a source
//!   slower than the key-frame interval, with still stretches longer than the
//!   checkpoint interval.

use super::linux_gst_rig_support::raw_coverage;
use super::linux_gst_rig_support::{click_onsets_ms, flash_edges_ms};
use super::tests::{
    assert_stitched_coverage, probe_media_duration_ms, run_take, write_synthetic_mp4, TakeReport,
    TakeSpec,
};
use crate::linux_gst_publisher::{ClosedFragment, FragmentTiming};
use crate::linux_source_publication::normalize_and_publish;

#[test]
fn final_fragment_uses_stop_clock_even_when_encoder_packet_extends_past_it() {
    let mut timing = FragmentTiming::new(0);
    let facts = timing.next_facts(&ClosedFragment {
        fragment_id: 0,
        offset_ns: 0,
        duration_ns: 3_000_000_000,
        is_final: true,
        stop_elapsed_ms: Some(1_982),
    });
    assert_eq!(facts.unwrap().end_ms, 1_982);
}

/// The bound on picture-to-sound offset the release promises.
const ALIGNMENT_BOUND_MS: u64 = 80;

const CLICKS_MS: &[u64] = &[3_000, 5_000, 10_000, 17_000, 20_000, 25_000, 33_000, 38_000];

/// One flash-and-click take at the given source caps; returns the offsets
/// (picture minus sound, ms) of every event and prints them.
fn alignment_offsets(caps: &'static str, frame_ms: u64, delayed_start: bool) -> Vec<i64> {
    // A slow first picture must not move flashes on the already-stitched take
    // clock. The native delay is reset even when a measurement fails.
    struct StartDelay;
    impl Drop for StartDelay {
        fn drop(&mut self) {
            unsafe { crate::linux_gst_native::sxc_linux_gst_test_set_state_delay(0, 0) };
        }
    }
    let _delay = delayed_start.then(|| {
        unsafe { crate::linux_gst_native::sxc_linux_gst_test_set_state_delay(0, 300) };
        StartDelay
    });
    let dir = tempfile::tempdir().unwrap();
    let mut spec = TakeSpec::new(15_000, 41_000, true);
    spec.caps = caps;
    spec.props = "pattern=black";
    spec.clicks = CLICKS_MS;
    let report = run_take(dir.path(), &spec);
    assert_stitched_coverage(&report, frame_ms, 400, 150);
    if delayed_start {
        assert!(
            report.first_frame_ms >= 250,
            "the delayed-first-picture case did not run"
        );
    }

    let edges = flash_edges_ms(&report.raw_path);
    let clicks = click_onsets_ms(&report.mic_path, CLICKS_MS, 300);
    assert_eq!(
        (edges.len(), clicks.len()),
        (CLICKS_MS.len(), CLICKS_MS.len()),
        "every flash and every click must be found: edges={edges:?} clicks={clicks:?}"
    );
    let mut offsets = Vec::new();
    for (n, truth) in CLICKS_MS.iter().enumerate() {
        // Stitching already prepends the first-picture lead. Its PTS are on
        // the take clock, just like mic.wav; adding that lead again is wrong.
        let picture = edges[n];
        let sound = clicks[n];
        let offset = i64::try_from(picture).unwrap() - i64::try_from(sound).unwrap();
        eprintln!(
            "alignment [{caps}] {n}: asked {truth} ms, picture {picture} ms in the stitched file (first-picture lead {} ms already included), sound {sound} ms, picture-sound {offset} ms",
            report.first_frame_ms
        );
        assert!(
            sound.abs_diff(*truth) <= 20,
            "the sound stand-in is off its own clock: {sound} vs {truth}"
        );
        offsets.push(offset);
    }
    offsets
}

#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime and ffprobe"]
fn picture_and_sound_stay_within_80_ms_across_fragment_boundaries() {
    // The same flashes at two source rates: an offset that follows the frame
    // period belongs to how a live test source stamps its pictures; one that
    // does not follow it belongs to the capture route.
    let at_30 = alignment_offsets("video/x-raw,framerate=30/1,width=320,height=180", 34, false);
    let at_60 = alignment_offsets("video/x-raw,framerate=60/1,width=320,height=180", 17, false);
    let delayed = alignment_offsets("video/x-raw,framerate=30/1,width=320,height=180", 34, true);
    let worst = |offsets: &[i64]| offsets.iter().map(|o| o.unsigned_abs()).max().unwrap();
    // How far the offset moves between the events, across the 15 s and 30 s
    // boundaries: the part that belongs to the route and not to the source.
    let spread = |offsets: &[i64]| offsets.iter().max().unwrap() - offsets.iter().min().unwrap();
    eprintln!(
        "alignment worst picture-sound offset: {} ms at 30 fps, {} ms at 60 fps (bound {ALIGNMENT_BOUND_MS} ms); spread between events {} ms and {} ms",
        worst(&at_30),
        worst(&at_60),
        spread(&at_30),
        spread(&at_60)
    );
    assert!(
        worst(&delayed) <= ALIGNMENT_BOUND_MS && spread(&delayed) <= 40,
        "delaying the first picture moved the measured flash-to-click alignment: {delayed:?}"
    );
    assert!(
        spread(&at_30) <= 40 && spread(&at_60) <= 40,
        "the offset moves between events: {at_30:?} and {at_60:?}"
    );
    assert!(
        worst(&at_30) <= ALIGNMENT_BOUND_MS && worst(&at_60) <= ALIGNMENT_BOUND_MS,
        "picture and sound are {} ms (30 fps) and {} ms (60 fps) apart; bound {ALIGNMENT_BOUND_MS} ms",
        worst(&at_30),
        worst(&at_60)
    );
}

#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime and ffprobe"]
fn a_sparse_source_still_closes_fragments_and_covers_the_take() {
    // One picture every 3 s: slower than the 15-frame key-frame interval, and
    // every still stretch is longer than the 2 s checkpoint interval.
    let dir = tempfile::tempdir().unwrap();
    let mut spec = TakeSpec::new(2_000, 14_000, false);
    spec.caps = "video/x-raw,framerate=1/3,width=320,height=180";
    let report = run_take(dir.path(), &spec);
    eprintln!(
        "sparse: fragments {:?} ms, stitched {:?}, take {} ms (first frame {} ms)",
        report.fragment_ms, report.raw, report.ended_ms, report.first_frame_ms
    );
    assert!(
        report.count >= 3,
        "a still stretch must not hold every fragment back: {} fragment(s)",
        report.count
    );
    // A fragment closes at the first picture after the interval: never longer
    // than the interval plus one picture period.
    for (index, length) in report.fragment_ms.iter().enumerate() {
        assert!(
            *length <= 2_000 + 3_000 + 400,
            "fragment {index} is {length} ms long: {:?}",
            report.fragment_ms
        );
    }
    assert_stitched_coverage(&report, 3_000, 700, 3_400);
    assert!(
        report.ended_ms.abs_diff(14_000) <= 200,
        "sparse Stop must own the take end, not the last packet duration: {} ms",
        report.ended_ms
    );

    // At 30000/1001 fps, x264's automatic GOP can put a natural keyframe
    // before splitmuxsink's requested 15 s keyframe. That request lands just
    // beyond the 15 s threshold. Look at the durable prefix while recording
    // is active: Stop would close the final fragment and hide a short prefix.
    let prefix_dir = tempfile::tempdir().unwrap();
    let root = prefix_dir.path();
    record_recovery::ManifestOwner::begin(
        root,
        record_recovery::CaptureStart::new("cap-natural-gop-prefix", 15_000),
    )
    .unwrap();
    let checkpoints = crate::checkpoint::Checkpoints::open(Some(&crate::CheckpointConfig {
        manifest_dir: root.to_string_lossy().into_owned(),
        interval_ms: 15_000,
    }))
    .unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let capture_stop = stop.clone();
    let raw = root.join("raw-prefix.mp4");
    let out_dir = root.to_path_buf();
    let started = std::time::Instant::now();
    let capture = std::thread::spawn(move || {
        super::capture_continuous(super::GstContinuousCapture {
            clock: crate::CaptureClock::default(),
            source: super::GstSource::Synthetic {
                caps: "video/x-raw,framerate=30000/1001,width=320,height=180".into(),
                props: String::new(),
            },
            raw_path: raw.to_str().unwrap(),
            out_dir: out_dir.to_str().unwrap(),
            duration_ms: u64::MAX / 4,
            start: started,
            stop: capture_stop,
            checkpoints,
            readiness: None,
            active_preview: None,
            region: None,
            region_validity: None,
            deadlines: Default::default(),
        })
    });
    if let Some(wait) = (started + std::time::Duration::from_secs(20))
        .checked_duration_since(std::time::Instant::now())
    {
        std::thread::sleep(wait);
    }
    let at_twenty = record_recovery::read_manifest(root);
    stop.store(true, std::sync::atomic::Ordering::Release);
    capture.join().unwrap().unwrap();
    let at_twenty = at_twenty.unwrap();
    let recoverable_ms = at_twenty
        .checkpoints
        .iter()
        .map(|checkpoint| checkpoint.facts.end_ms)
        .max()
        .unwrap_or(0);
    assert!(
        recoverable_ms >= 14_000,
        "a crash at 20 s would recover only {recoverable_ms} ms with x264's natural GOP; expected the first ~15 s checkpoint before Stop"
    );
}

/// The old rigs measured the take on `source.mp4`, which the normalizer pads or
/// cuts to the take's end: a stitched file that covers a third of the take
/// still gave a full-length `source.mp4`. The coverage check reads the stitched
/// file itself and refuses it.
#[test]
fn the_normalizer_hides_a_short_stitched_file_but_the_coverage_check_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let raw = dir.path().join("raw.mp4");
    write_synthetic_mp4(&raw, "3");
    let source = dir.path().join("source.mp4");
    normalize_and_publish(&raw, &source, 10_000, 30, "ffmpeg", "ffprobe", None).unwrap();
    // What the old rigs asserted: it passes although only 3 s of the 10 s exist.
    assert!(probe_media_duration_ms(&source).abs_diff(10_000) <= 1_120);

    let report = TakeReport {
        source_ms: probe_media_duration_ms(&source),
        count: 1,
        audio_ms: None,
        samples: Vec::new(),
        raw: raw_coverage(&raw, probe_media_duration_ms(&raw)),
        ended_ms: 10_000,
        first_frame_ms: 0,
        fragment_ms: vec![3_000],
        raw_path: raw,
        mic_path: dir.path().join("mic.wav"),
    };
    let verdict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_stitched_coverage(&report, 34, 400, 150)
    }));
    assert!(
        verdict.is_err(),
        "a stitched file of {} ms must not pass for a 10 s take",
        report.raw.duration_ms
    );
}

/// A stitched file starts at take zero, including the first-picture lead.
/// Subtracting that lead must not hide a missing second from the actual file.
#[test]
fn coverage_does_not_subtract_lead_already_in_the_stitched_file() {
    let report = TakeReport {
        source_ms: 17_000,
        count: 1,
        audio_ms: None,
        samples: Vec::new(),
        raw: super::linux_gst_rig_support::RawCoverage {
            duration_ms: 16_000,
            first_pts_ms: 0,
            last_pts_ms: 15_967,
            max_gap_ms: 34,
        },
        ended_ms: 17_000,
        first_frame_ms: 1_000,
        fragment_ms: vec![16_000],
        raw_path: "unused.mp4".into(),
        mic_path: "unused.wav".into(),
    };
    let verdict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_stitched_coverage(&report, 34, 400, 150)
    }));
    assert!(
        verdict.is_err(),
        "the coverage check hid a missing second by subtracting the first-picture lead twice"
    );
}
