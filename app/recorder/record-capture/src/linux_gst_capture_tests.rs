//! Unit and native pipeline tests for continuous GStreamer fragment capture.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use record_recovery::{
    owner_state, read_manifest, recover_interrupted, verify_media, CaptureStart, ManifestOwner,
    OwnerState, RecoveryState,
};

use super::linux_gst_rig_support::{raw_coverage, RawCoverage};
use super::{
    admit_preview_frame, capture_continuous, GstContinuousCapture, GstSource, PREVIEW_FRAME_BYTES,
};
use crate::active_capture_preview::ActiveCapturePreview;
use crate::checkpoint::Checkpoints;
use crate::linux_gst_publisher::{
    BackgroundGstPublisher, ClosedFragment, FragmentOrderer, FragmentTiming,
};
use crate::linux_region_session_geometry::RegionFrameGeometry;
use crate::linux_source_publication::normalize_and_publish;
use crate::{CaptureReadiness, CaptureRegion, CheckpointConfig};

#[test]
#[ignore = "requires native Linux GStreamer videotestsrc, x264, splitmuxsink and ffprobe"]
fn quiet_region_revocation_stops_and_keeps_only_cropped_prefix() {
    let dir = tempfile::tempdir().unwrap();
    ManifestOwner::begin(dir.path(), CaptureStart::new("cap-quiet-region", 15_000)).unwrap();
    let geometry = RegionFrameGeometry::default();
    geometry.observe_serial(7);
    geometry.observe(128, 128);
    let validity = geometry.validity();
    let readiness = CaptureReadiness::default();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let thread_ready = readiness.clone();
    let root = dir.path().to_path_buf();
    let (sender, receiver) = std::sync::mpsc::channel();
    let capture = std::thread::spawn(move || {
        let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
            manifest_dir: root.to_string_lossy().into_owned(),
            interval_ms: 15_000,
        }))
        .unwrap();
        let raw = root.join("raw.mp4");
        let result = capture_continuous(GstContinuousCapture {
            clock: crate::CaptureClock::default(),
            source: GstSource::SyntheticRegion {
                caps: "video/x-raw,framerate=1/3,width=128,height=128".into(),
                props: "pattern=ball".into(),
                source_serial: 7,
            },
            raw_path: raw.to_str().unwrap(),
            out_dir: root.to_str().unwrap(),
            duration_ms: 60_000,
            start: Instant::now(),
            stop: thread_stop,
            checkpoints,
            readiness: Some(thread_ready),
            active_preview: None,
            region: CaptureRegion::new(32, 32, 64, 64, 128, 128),
            region_validity: Some(validity),
            deadlines: Default::default(),
        });
        sender.send(result).unwrap();
    });
    let first_deadline = Instant::now() + Duration::from_secs(5);
    while !readiness.status().ready && Instant::now() < first_deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if !readiness.status().ready {
        stop.store(true, Ordering::Release);
        capture.join().unwrap();
        panic!("synthetic Region never delivered its first cropped frame");
    }
    geometry.source_lost();
    let revoked_at = Instant::now();
    let result = receiver.recv_timeout(Duration::from_secs(2));
    if result.is_err() {
        stop.store(true, Ordering::Release);
    }
    capture.join().unwrap();
    let outcome = result
        .expect("quiet revoked source must stop without another buffer")
        .unwrap();
    assert!(revoked_at.elapsed() < Duration::from_secs(2));
    assert!(stop.load(Ordering::Acquire));
    assert!(outcome
        .notes
        .iter()
        .any(|note| note.contains("Choose the area again")));
    let manifest = read_manifest(dir.path()).unwrap();
    assert_eq!(manifest.checkpoints.len(), 1, "retain the cropped prefix");
    let media = manifest.checkpoints[0].media.as_ref().unwrap();
    assert_eq!((media.width, media.height), (Some(64), Some(64)));
}

fn closed_fragment(
    fragment_id: u32,
    offset_ns: u64,
    duration_ns: u64,
    is_final: bool,
    stop_elapsed_ms: Option<u64>,
) -> ClosedFragment {
    ClosedFragment {
        fragment_id,
        offset_ns,
        duration_ns,
        is_final,
        stop_elapsed_ms,
    }
}

pub(crate) fn write_synthetic_mp4(path: &Path, duration_secs: &str) {
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x48:rate=30",
            "-t",
            duration_secs,
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(path)
        .status()
        .expect("ffmpeg must run synthetic fixture");
    assert!(
        status.success(),
        "ffmpeg failed creating {}",
        path.display()
    );
}

pub(crate) fn probe_media_duration_ms(path: &Path) -> u64 {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .expect("ffprobe must inspect synthetic output");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let secs: f64 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    (secs * 1000.0).round() as u64
}

fn decode_video_cleanly(path: &Path) {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-f", "null", "-"])
        .output()
        .expect("ffmpeg must decode output");
    assert!(
        out.status.success(),
        "decode failed for {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn fragment_orderer_emits_out_of_order_closed_fragments_in_sequence() {
    let mut orderer = FragmentOrderer::default();
    assert!(orderer
        .push(closed_fragment(
            2,
            30_000_000_000,
            5_000_000_000,
            true,
            Some(35_000)
        ))
        .is_empty());
    assert!(orderer.has_pending());
    assert!(orderer
        .push(closed_fragment(
            1,
            15_000_000_000,
            15_000_000_000,
            false,
            None
        ))
        .is_empty());
    let ready = orderer.push(closed_fragment(0, 0, 15_000_000_000, false, None));
    let ids: Vec<u32> = ready.iter().map(|f| f.fragment_id).collect();
    assert_eq!(ids, vec![0, 1, 2]);
    assert!(!orderer.has_pending());
}

#[test]
fn fragment_timing_preserves_lead_gaps_and_stop_clock_without_overlap() {
    let mut timing = FragmentTiming::new(250);
    let f0 = timing
        .next_facts(&closed_fragment(0, 5_000_000, 15_000_000_000, false, None))
        .unwrap();
    assert_eq!((f0.start_ms, f0.end_ms), (250, 15_250));
    let f1 = timing
        .next_facts(&closed_fragment(
            1,
            15_005_000_000,
            15_000_000_000,
            false,
            None,
        ))
        .unwrap();
    assert_eq!((f1.start_ms, f1.end_ms), (15_250, 30_250));
    let f2 = timing
        .next_facts(&closed_fragment(
            2,
            30_005_000_000,
            1_000_000_000,
            true,
            Some(35_000),
        ))
        .unwrap();
    assert_eq!((f2.start_ms, f2.end_ms), (30_250, 35_000));
    assert_eq!(timing.last_end_ms(), 35_000);
}

#[test]
fn admit_preview_frame_requires_complete_bgra_frame_and_publishes_pixels() {
    let preview = ActiveCapturePreview::default();
    preview.enable();
    let generation = preview.begin_segment().unwrap();
    let readiness = CaptureReadiness::default();
    let start = Instant::now();

    admit_preview_frame(
        &vec![0u8; PREVIEW_FRAME_BYTES - 1],
        start,
        Some(&readiness),
        Some(&(preview.clone(), generation)),
    );
    assert!(!readiness.status().ready);
    assert!(preview.snapshot().frame.is_none());

    let mut frame = vec![0u8; PREVIEW_FRAME_BYTES];
    frame[..4].copy_from_slice(&[7, 11, 13, 255]);
    admit_preview_frame(
        &frame,
        start,
        Some(&readiness),
        Some(&(preview.clone(), generation)),
    );
    assert!(readiness.status().ready);
    let observed = preview.snapshot().frame.unwrap();
    assert_eq!(&observed.encoded()[..2], b"BM");
    assert_eq!(&observed.encoded()[54..58], &[7, 11, 13, 255]);
}

#[test]
fn a_failed_final_fragment_keeps_the_closed_media_for_recovery() {
    let dir = tempfile::tempdir().unwrap();
    ManifestOwner::begin(dir.path(), CaptureStart::new("cap-gst-failed-tail", 1_000)).unwrap();
    let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: dir.path().to_string_lossy().into_owned(),
        interval_ms: 1_000,
    }))
    .unwrap();
    let publisher = BackgroundGstPublisher::start(
        checkpoints,
        dir.path().join("raw.mp4"),
        dir.path().to_path_buf(),
        Arc::new(std::sync::atomic::AtomicU64::new(0)),
    )
    .unwrap();
    let reserver = publisher.stage_reserver();
    let first = reserver.reserve_fragment_path(0).unwrap();
    let last = reserver.reserve_fragment_path(1).unwrap();
    write_synthetic_mp4(&first, "1");
    write_synthetic_mp4(&last, "3");
    publisher
        .submit(closed_fragment(0, 0, 1_000_000_000, false, None))
        .unwrap();
    // A one-second excess is too large to explain as one 30 fps packet. The
    // strict 200 ms span check must reject it without deleting this closed MP4.
    publisher
        .submit(closed_fragment(
            1,
            1_000_000_000,
            3_000_000_000,
            true,
            Some(2_000),
        ))
        .unwrap();
    assert!(publisher.finish(Duration::from_secs(30)).is_err());
    let kept = dir.path().join("unpublished-fragment-000001.mp4");
    assert!(
        kept.is_file(),
        "failed publication deleted the closed fragment"
    );
    let media = verify_media("ffmpeg", "ffprobe", &kept).unwrap();
    assert!(media.duration_ms >= 2_900, "closed fragment was truncated");
    let manifest = read_manifest(dir.path()).unwrap();
    assert_eq!(manifest.checkpoints.len(), 1);
    assert!(manifest.has_open_segment());
}

#[test]
fn a_trim_verification_failure_keeps_the_playable_closed_fragment() {
    let dir = tempfile::tempdir().unwrap();
    ManifestOwner::begin(dir.path(), CaptureStart::new("cap-gst-failed-trim", 1_000)).unwrap();
    let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: dir.path().to_string_lossy().into_owned(),
        interval_ms: 1_000,
    }))
    .unwrap();
    let publisher = BackgroundGstPublisher::start(
        checkpoints,
        dir.path().join("raw.mp4"),
        dir.path().to_path_buf(),
        Arc::new(std::sync::atomic::AtomicU64::new(0)),
    )
    .unwrap();
    let stage = publisher.stage_reserver().reserve_fragment_path(0).unwrap();
    // The correction's x264 output cannot keep this MPEG4 input codec. The
    // corrected file must be refused and the original playable file retained.
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x48:rate=1/3",
        ])
        .args(["-t", "3", "-c:v", "mpeg4"])
        .arg(&stage)
        .status()
        .unwrap();
    assert!(status.success());
    let original = verify_media("ffmpeg", "ffprobe", &stage).unwrap();
    assert_eq!(original.codec_name.as_deref(), Some("mpeg4"));
    publisher
        .submit(closed_fragment(0, 0, 3_000_000_000, true, Some(2_000)))
        .unwrap();
    assert!(publisher.finish(Duration::from_secs(30)).is_err());
    let kept = dir.path().join("unpublished-fragment-000000.mp4");
    let retained = verify_media("ffmpeg", "ffprobe", &kept).unwrap();
    assert_eq!(retained.codec_name.as_deref(), Some("mpeg4"));
    assert_eq!(retained.duration_ms, original.duration_ms);
    assert!(read_manifest(dir.path()).unwrap().checkpoints.is_empty());
}

#[test]
fn an_implausibly_long_nominal_packet_cannot_authorize_a_large_stop_trim() {
    let dir = tempfile::tempdir().unwrap();
    ManifestOwner::begin(dir.path(), CaptureStart::new("cap-gst-long-packet", 1_000)).unwrap();
    let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: dir.path().to_string_lossy().into_owned(),
        interval_ms: 1_000,
    }))
    .unwrap();
    let publisher = BackgroundGstPublisher::start(
        checkpoints,
        dir.path().join("raw.mp4"),
        dir.path().to_path_buf(),
        Arc::new(std::sync::atomic::AtomicU64::new(0)),
    )
    .unwrap();
    let stage = publisher.stage_reserver().reserve_fragment_path(0).unwrap();
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x48:rate=1/30",
        ])
        .args(["-t", "30", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&stage)
        .status()
        .unwrap();
    assert!(status.success());
    let original = verify_media("ffmpeg", "ffprobe", &stage).unwrap();
    assert_eq!(original.codec_name.as_deref(), Some("h264"));
    assert!(original.duration_ms >= 29_000);
    publisher
        .submit(closed_fragment(0, 0, 30_000_000_000, true, Some(2_000)))
        .unwrap();
    assert!(publisher.finish(Duration::from_secs(30)).is_err());
    let kept = dir.path().join("unpublished-fragment-000000.mp4");
    let retained = verify_media("ffmpeg", "ffprobe", &kept).unwrap();
    assert_eq!(retained.duration_ms, original.duration_ms);
    assert!(read_manifest(dir.path()).unwrap().checkpoints.is_empty());
}

#[test]
fn a_final_fragment_cannot_begin_at_or_after_the_stop_clock() {
    let mut timing = FragmentTiming::new(0);
    timing
        .next_facts(&closed_fragment(0, 0, 1_000_000_000, false, None))
        .unwrap();
    let final_facts = timing.next_facts(&closed_fragment(
        1,
        1_000_000_000,
        3_000_000_000,
        true,
        Some(1_000),
    ));
    assert!(final_facts.is_err(), "final fact exceeded measured Stop");
}

#[test]
fn background_publisher_publishes_staged_fragments_and_recovers_on_interruption() {
    let dir = tempfile::tempdir().unwrap();
    ManifestOwner::begin(dir.path(), CaptureStart::new("cap-gst-unit", 1_000)).unwrap();
    let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: dir.path().to_string_lossy().into_owned(),
        interval_ms: 1_000,
    }))
    .unwrap();
    let first_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let publisher = BackgroundGstPublisher::start(
        checkpoints,
        dir.path().join("raw.mp4"),
        dir.path().to_path_buf(),
        first_ms,
    )
    .unwrap();
    let reserver = publisher.stage_reserver();

    let p0 = reserver.reserve_fragment_path(0).unwrap();
    let p1 = reserver.reserve_fragment_path(1).unwrap();
    let p2 = reserver.reserve_fragment_path(2).unwrap();
    write_synthetic_mp4(&p0, "1");
    write_synthetic_mp4(&p1, "1");
    write_synthetic_mp4(&p2, "0.5");

    publisher
        .submit(closed_fragment(0, 0, 1_000_000_000, false, None))
        .unwrap();
    publisher
        .submit(closed_fragment(
            1,
            1_000_000_000,
            1_000_000_000,
            false,
            None,
        ))
        .unwrap();
    // Simulate kill during fragment 2: fragment 2 never closes and is never submitted.
    drop(publisher);

    let manifest = read_manifest(dir.path()).unwrap();
    assert_eq!(manifest.checkpoints.len(), 2);
    assert!(manifest.has_open_segment() || manifest.receipt.is_none());

    let recovered = recover_interrupted(dir.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .expect("closed fragments must recover");
    assert_eq!(recovered.receipt.state, RecoveryState::Recovered);
    assert_eq!(recovered.receipt.recovered_segments, 2);
    let rec_path = dir.path().join(recovered.receipt.source.unwrap());
    decode_video_cleanly(&rec_path);
    assert!(probe_media_duration_ms(&rec_path) >= 1_800);
}

fn spawn_stop_after(stop: Arc<AtomicBool>, delay: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        stop.store(true, Ordering::Release);
    });
}

/// What one synthetic take is made of.
#[derive(Clone)]
pub(crate) struct TakeSpec {
    pub(crate) interval_ms: u64,
    pub(crate) duration_ms: u64,
    pub(crate) with_audio: bool,
    pub(crate) caps: &'static str,
    /// `name=value,...` for the synthetic picture source.
    pub(crate) props: &'static str,
    /// `tick-interval` of the audio source in nanoseconds (None: one second).
    pub(crate) tick_ns: Option<u64>,
    /// Take-clock times (ms) at which the picture flashes and the sound clicks
    /// together. Empty: the audio helper plays plain ticks.
    pub(crate) clicks: &'static [u64],
}

impl TakeSpec {
    pub(crate) fn new(interval_ms: u64, duration_ms: u64, with_audio: bool) -> Self {
        Self {
            interval_ms,
            duration_ms,
            with_audio,
            caps: "video/x-raw,framerate=30/1,width=320,height=180",
            props: "",
            tick_ns: None,
            clicks: &[],
        }
    }
}

/// The microphone stand-in of the alignment rig: a mono wav whose sample index
/// is the take clock (sample 0 is the clock's zero), with a 10 ms 1 kHz click
/// at each of `clicks` (ms).
fn spawn_click_audio(
    path: std::path::PathBuf,
    start: Instant,
    stop: Arc<AtomicBool>,
    clicks: &'static [u64],
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let format = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, format).unwrap();
        let mut index = 0u64;
        loop {
            let stopping = stop.load(Ordering::Acquire);
            let due = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX) * 48;
            while index < due {
                let in_click = clicks
                    .iter()
                    .any(|c| index >= c * 48 && index < c * 48 + 480);
                let sample = if in_click {
                    ((index as f64 * std::f64::consts::TAU * 1000.0 / 48_000.0).sin() * 20_000.0)
                        as i16
                } else {
                    0
                };
                writer.write_sample(sample).unwrap();
                index += 1;
            }
            if stopping {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        writer.finalize().unwrap();
    })
}

/// Flip the synthetic picture between black and white at each of `clicks`.
fn spawn_flashes(start: Instant, clicks: &'static [u64]) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        for (index, at_ms) in clicks.iter().enumerate() {
            let due = start + Duration::from_millis(*at_ms);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            let value = if index % 2 == 0 { c"white" } else { c"black" };
            let shown = unsafe {
                crate::linux_gst_native::sxc_linux_gst_test_set_source_arg(
                    c"pattern".as_ptr(),
                    value.as_ptr(),
                )
            };
            // The take may already be over; the rig's own count check catches a
            // flash that never reached a live pipeline.
            let _ = shown;
        }
    })
}

/// What a take measured, on the stitched file before normalization and on the
/// published files after it.
pub(crate) struct TakeReport {
    pub(crate) source_ms: u64,
    pub(crate) count: usize,
    pub(crate) audio_ms: Option<u64>,
    pub(crate) samples: Vec<(u64, u64)>,
    pub(crate) raw: RawCoverage,
    pub(crate) ended_ms: u64,
    pub(crate) first_frame_ms: u64,
    pub(crate) fragment_ms: Vec<u64>,
    pub(crate) raw_path: std::path::PathBuf,
    pub(crate) mic_path: std::path::PathBuf,
}

pub(crate) fn run_take(dir: &Path, spec: &TakeSpec) -> TakeReport {
    let interval_ms = spec.interval_ms;
    ManifestOwner::begin(dir, CaptureStart::new("cap-synth", interval_ms)).unwrap();
    let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: dir.to_string_lossy().into_owned(),
        interval_ms,
    }))
    .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let readiness = CaptureReadiness::default();
    let preview = ActiveCapturePreview::default();
    preview.enable();
    let raw = dir.join("raw.mp4");
    let source = dir.join("source.mp4");
    let mic = dir.join("mic.wav");

    let audio_handle = if spec.with_audio && spec.clicks.is_empty() {
        let mic_path = mic.clone();
        let stop_a = stop.clone();
        let tick = spec
            .tick_ns
            .map(|ns| format!("tick-interval={ns}"))
            .unwrap_or_else(|| "tick-interval=1000000000".into());
        Some(std::thread::spawn(move || {
            let mut child = Command::new("gst-launch-1.0")
                .args([
                    "-q",
                    "-e",
                    "audiotestsrc",
                    "is-live=true",
                    "wave=ticks",
                    &tick,
                    "!",
                    "audio/x-raw,rate=48000,channels=2",
                    "!",
                    "wavenc",
                    "!",
                    "filesink",
                    "buffer-mode=2",
                    &format!("location={}", mic_path.display()),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("audiotestsrc pipeline must start");
            while !stop_a.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = Command::new("kill")
                .args(["-INT", &child.id().to_string()])
                .status();
            let status = child.wait().unwrap();
            assert!(status.success(), "audiotestsrc exited with {status}");
        }))
    } else {
        None
    };
    if spec.with_audio && spec.clicks.is_empty() {
        let waiting = Instant::now();
        while std::fs::metadata(&mic).map_or(0, |m| m.len()) < 44 + 4096 {
            assert!(
                waiting.elapsed() < Duration::from_secs(10),
                "the audio source never produced data"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    let start = Instant::now();
    let click_handles = (!spec.clicks.is_empty()).then(|| {
        (
            spawn_click_audio(mic.clone(), start, stop.clone(), spec.clicks),
            spawn_flashes(start, spec.clicks),
        )
    });

    let preview_samples = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sampler_stop = stop.clone();
    let sampler_preview = preview.clone();
    let sampler_out = preview_samples.clone();
    let sampler = std::thread::spawn(move || {
        while !sampler_stop.load(Ordering::Acquire) {
            if let Some(frame) = sampler_preview.snapshot().frame {
                let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                sampler_out
                    .lock()
                    .unwrap()
                    .push((elapsed, frame.captured_at_ms()));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });

    spawn_stop_after(stop.clone(), Duration::from_millis(spec.duration_ms));
    let outcome = capture_continuous(GstContinuousCapture {
        clock: crate::CaptureClock::default(),
        source: GstSource::Synthetic {
            caps: spec.caps.into(),
            props: spec.props.into(),
        },
        raw_path: raw.to_str().unwrap(),
        out_dir: dir.to_str().unwrap(),
        duration_ms: u64::MAX / 4,
        start,
        stop: stop.clone(),
        checkpoints,
        readiness: Some(readiness.clone()),
        active_preview: Some(preview),
        region: None,
        region_validity: None,
        deadlines: Default::default(),
    })
    .unwrap();
    let (ended_ms, checkpoints) = (outcome.ended_ms, outcome.checkpoints);
    let _ = sampler.join();
    if let Some(handle) = audio_handle {
        handle.join().unwrap();
    }
    if let Some((audio, flashes)) = click_handles {
        audio.join().unwrap();
        flashes.join().unwrap();
    }

    assert!(readiness.status().ready, "readiness must be proved");
    let owner = checkpoints.expect("checkpoints preserved");
    let manifest = read_manifest(dir).unwrap();
    let count = manifest.checkpoints.len();
    let first_frame_ms = manifest.checkpoints[0].facts.start_ms;
    let fragment_ms: Vec<u64> = manifest
        .checkpoints
        .iter()
        .map(|c| c.facts.end_ms - c.facts.start_ms)
        .collect();
    owner.stitch("ffmpeg", "ffprobe", "raw.mp4").unwrap();
    // Coverage is measured on the stitched file BEFORE normalization: the
    // normalizer pads a short file out to the take's end and would hide it.
    let raw_duration_ms = probe_media_duration_ms(&raw);
    let coverage = raw_coverage(&raw, raw_duration_ms);
    let normalized =
        normalize_and_publish(&raw, &source, ended_ms, 30, "ffmpeg", "ffprobe", None).unwrap();
    assert_eq!(normalized.media.codec_name.as_deref(), Some("h264"));
    decode_video_cleanly(&source);
    let source_ms = probe_media_duration_ms(&source);
    let audio_ms = spec.with_audio.then(|| probe_media_duration_ms(&mic));
    let samples = preview_samples.lock().unwrap().clone();
    TakeReport {
        source_ms,
        count,
        audio_ms,
        samples,
        raw: coverage,
        ended_ms,
        first_frame_ms,
        fragment_ms,
        raw_path: raw,
        mic_path: mic,
    }
}

/// What the stitched file must show for a take of `ended_ms`: it starts at take
/// zero, ends within one frame period plus `slack_ms` of the take's end,
/// and has no hole longer than `max_gap_ms` between two frames.
pub(crate) fn assert_stitched_coverage(
    report: &TakeReport,
    frame_period_ms: u64,
    slack_ms: u64,
    max_gap_ms: u64,
) {
    let raw = &report.raw;
    // The stitcher fills the first-picture lead; the file covers the full take.
    let expected_ms = report.ended_ms;
    eprintln!(
        "stitched coverage: take {} ms, first frame {} ms, stitched {} ms ({} to {} ms, widest hole {} ms), fragments {:?}",
        report.ended_ms,
        report.first_frame_ms,
        raw.duration_ms,
        raw.first_pts_ms,
        raw.last_pts_ms,
        raw.max_gap_ms,
        report.fragment_ms
    );
    assert!(
        raw.first_pts_ms <= frame_period_ms,
        "stitched file starts at {} ms: {raw:?}",
        raw.first_pts_ms
    );
    assert!(
        raw.duration_ms.abs_diff(expected_ms) <= frame_period_ms + slack_ms,
        "stitched duration {} ms vs the take's {} ms (first-picture lead {} ms already included): {raw:?}",
        raw.duration_ms,
        expected_ms,
        report.first_frame_ms
    );
    assert!(
        raw.last_pts_ms + frame_period_ms + slack_ms >= expected_ms,
        "last frame at {} ms leaves the take's end {} ms uncovered: {raw:?}",
        raw.last_pts_ms,
        expected_ms
    );
    assert!(
        raw.max_gap_ms <= max_gap_ms,
        "a hole of {} ms between two frames (limit {max_gap_ms}): {raw:?}",
        raw.max_gap_ms
    );
}

#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime"]
fn encoder_branch_links_and_delivers_a_playable_take_and_preview_frames() {
    // 1. Multi-fragment capture across 1.5s checkpoint boundary with continuous preview.
    let dir = tempfile::tempdir().unwrap();
    let report = run_take(dir.path(), &TakeSpec::new(1_500, 4_000, false));
    assert!(
        report.count >= 2,
        "expected >= 2 closed fragments, got {}",
        report.count
    );
    assert_stitched_coverage(&report, 34, 400, 150);
    assert!(
        report.source_ms.abs_diff(4_000) <= 1_120,
        "source_ms={}",
        report.source_ms
    );
    let first_at = report
        .samples
        .first()
        .expect("preview samples before boundary")
        .1;
    let last_at = report
        .samples
        .last()
        .expect("preview samples after boundary")
        .1;
    assert!(
        last_at > 2_000 && last_at > first_at,
        "preview must continue across boundary: first={first_at} last={last_at}"
    );

    // 2. Stop in the first second (150ms) succeeds cleanly.
    let early_dir = tempfile::tempdir().unwrap();
    let early = run_take(early_dir.path(), &TakeSpec::new(15_000, 150, false));
    assert_eq!(early.count, 1);
    assert!(
        early.source_ms > 0 && early.source_ms <= 600,
        "early_ms={}",
        early.source_ms
    );

    // 3. Stop right at a fragment boundary (1500ms): the stitched file covers
    // the whole take and never ends before the boundary it stopped at.
    let boundary_dir = tempfile::tempdir().unwrap();
    let boundary = run_take(boundary_dir.path(), &TakeSpec::new(1_500, 1_500, false));
    assert!(boundary.count >= 1);
    assert_stitched_coverage(&boundary, 34, 400, 150);
    assert!(
        boundary.source_ms.abs_diff(1_500) <= 600,
        "bnd_ms={}",
        boundary.source_ms
    );

    // 4. Pre-first-frame stop returns typed refusal without hanging.
    let pre_dir = tempfile::tempdir().unwrap();
    ManifestOwner::begin(pre_dir.path(), CaptureStart::new("cap-pre", 15_000)).unwrap();
    let pre_cp = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: pre_dir.path().to_string_lossy().into_owned(),
        interval_ms: 15_000,
    }))
    .unwrap();
    let pre_stop = Arc::new(AtomicBool::new(true));
    let pre_err = capture_continuous(GstContinuousCapture {
        clock: crate::CaptureClock::default(),
        source: GstSource::Synthetic {
            caps: "video/x-raw,framerate=30/1,width=320,height=180".into(),
            props: String::new(),
        },
        raw_path: pre_dir.path().join("raw.mp4").to_str().unwrap(),
        out_dir: pre_dir.path().to_str().unwrap(),
        duration_ms: 15_000,
        start: Instant::now(),
        stop: pre_stop,
        checkpoints: pre_cp,
        readiness: None,
        active_preview: None,
        region: None,
        region_validity: None,
        deadlines: Default::default(),
    })
    .err()
    .expect("stop before first frame must error");
    assert!(pre_err.cause.contains("before the first video frame"));
}

#[test]
fn synthetic_kill_child_helper() {
    let Ok(dir) = std::env::var("SHELLX_GST_SYNTHETIC_KILL_DIR") else {
        return;
    };
    let dir_path = Path::new(&dir);
    ManifestOwner::begin(dir_path, CaptureStart::new("cap-kill", 15_000)).unwrap();
    let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: dir.clone(),
        interval_ms: 15_000,
    }))
    .unwrap();
    let _ = capture_continuous(GstContinuousCapture {
        clock: crate::CaptureClock::default(),
        source: GstSource::Synthetic {
            caps: "video/x-raw,framerate=30/1,width=320,height=180".into(),
            props: String::new(),
        },
        raw_path: dir_path.join("raw.mp4").to_str().unwrap(),
        out_dir: &dir,
        duration_ms: 120_000,
        start: Instant::now(),
        stop: Arc::new(AtomicBool::new(false)),
        checkpoints,
        readiness: None,
        active_preview: None,
        region: None,
        region_validity: None,
        deadlines: Default::default(),
    });
}

fn verify_interrupted_kill_at(kill_after_secs: u64, expected_segments: u64) {
    let dir = tempfile::tempdir().unwrap();
    let child_exe = std::env::current_exe().unwrap();
    let mut child = Command::new(&child_exe)
        .args([
            "--exact",
            "linux_gst_capture::tests::synthetic_kill_child_helper",
            "--nocapture",
        ])
        .env("SHELLX_GST_SYNTHETIC_KILL_DIR", dir.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(kill_after_secs) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let manifest_before_kill = read_manifest(dir.path()).unwrap();
    assert!(
        manifest_before_kill.checkpoints.len() as u64 >= expected_segments,
        "expected >= {expected_segments} closed checkpoints before {kill_after_secs}s kill, got {}",
        manifest_before_kill.checkpoints.len()
    );
    child.kill().unwrap();
    child.wait().unwrap();

    let state = owner_state(&manifest_before_kill.start);
    assert_eq!(state, OwnerState::Dead);
    let recovered = recover_interrupted(dir.path(), "ffmpeg", "ffprobe", state)
        .unwrap()
        .expect("interrupted take must recover");
    assert_eq!(recovered.receipt.state, RecoveryState::Recovered);
    assert_eq!(recovered.receipt.recovered_segments, expected_segments);
    let rec_path = dir.path().join(recovered.receipt.source.unwrap());
    decode_video_cleanly(&rec_path);
    let rec_ms = probe_media_duration_ms(&rec_path);
    let expected_ms = expected_segments * 15_000;
    assert!(
        rec_ms.abs_diff(expected_ms) <= 1_120,
        "recovered duration {rec_ms}ms vs expected {expected_ms}ms"
    );
}

#[test]
#[ignore = "runs real 10/14/16/31/46s synthetic A/V takes and 20/40s kill recovery"]
fn continuous_capture_delivers_whole_takes_with_audio_sync_and_interrupted_recovery() {
    for (secs, expected_chunks) in [(10, 1), (14, 1), (16, 2), (31, 3), (46, 4)] {
        let dir = tempfile::tempdir().unwrap();
        let report = run_take(dir.path(), &TakeSpec::new(15_000, secs * 1_000, true));
        assert_eq!(report.count, expected_chunks, "{secs}s checkpoint count");
        // The stitched file, before the normalizer pads it: it must itself
        // cover the take, with no hole at a fragment boundary.
        assert_stitched_coverage(&report, 34, 400, 150);
        let (source_ms, audio_ms) = (report.source_ms, report.audio_ms.unwrap());
        assert!(
            source_ms.abs_diff(secs * 1_000) <= 1_120,
            "{secs}s source_ms={source_ms}"
        );
        // Lengths only: that the sound file and the take are equally long. The
        // picture-to-sound alignment is measured by its own rig.
        assert!(
            source_ms.abs_diff(audio_ms) <= 450,
            "{secs}s length difference: video={source_ms}ms audio={audio_ms}ms"
        );
        if secs >= 16 {
            let last_preview_ms = report.samples.last().expect("preview across boundary").1;
            assert!(
                last_preview_ms > 15_000,
                "{secs}s preview stalled before boundary: last={last_preview_ms}"
            );
        }
        let media = verify_media("ffmpeg", "ffprobe", &dir.path().join("source.mp4")).unwrap();
        assert!(!media.has_audio);
    }

    verify_interrupted_kill_at(20, 1);
    verify_interrupted_kill_at(40, 2);
}
