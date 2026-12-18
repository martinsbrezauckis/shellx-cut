//! What survives when a take goes wrong: the open fragment after an error, the
//! closed fragments that were never published, a backlog of fragments, a
//! checkpoint worker that does not finish, and a mid-take size change.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use std::time::{Duration, Instant};

use record_recovery::{read_manifest, verify_media, CaptureStart, ManifestOwner};

use super::linux_gst_rig_support::raw_coverage;
use super::{capture_continuous, GstContinuousCapture, GstSource};
use crate::checkpoint::Checkpoints;
use crate::linux_gst_native::{sxc_linux_gst_test_post_error, sxc_linux_gst_test_resize};
use crate::linux_gst_publisher::{BackgroundGstPublisher, ClosedFragment, PUBLISH_QUEUE_LIMIT};
use crate::{CaptureReadiness, CheckpointConfig};

fn wait_for_first_picture(
    readiness: &CaptureReadiness,
    stop: &AtomicBool,
) -> Result<(), &'static str> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !readiness.status().ready && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if !readiness.status().ready {
        stop.store(true, std::sync::atomic::Ordering::Release);
        return Err("synthetic capture never delivered its first picture");
    }
    Ok(())
}

fn fragment(fragment_id: u32) -> ClosedFragment {
    ClosedFragment {
        fragment_id,
        offset_ns: u64::from(fragment_id) * 1_000_000_000,
        duration_ns: 1_000_000_000,
        is_final: false,
        stop_elapsed_ms: None,
    }
}

/// A publisher on a manifest folder (`manifest`), or the single-file variant
/// whose worker only counts fragments (for the queue and wait tests, where a
/// real publish would fail on fragments nobody wrote).
fn open_publisher(dir: &Path, stall: Duration, manifest: bool) -> BackgroundGstPublisher {
    let checkpoints = if manifest {
        ManifestOwner::begin(dir, CaptureStart::new("cap-survive", 1_000)).unwrap();
        Checkpoints::open(Some(&CheckpointConfig {
            manifest_dir: dir.to_string_lossy().into_owned(),
            interval_ms: 1_000,
        }))
        .unwrap()
    } else {
        None
    };
    BackgroundGstPublisher::start_with_stall(
        checkpoints,
        dir.join("raw.mp4"),
        dir.to_path_buf(),
        Arc::new(AtomicU64::new(0)),
        stall,
    )
    .unwrap()
}

#[test]
fn closed_fragments_that_were_staged_but_not_published_are_kept_not_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let publisher = open_publisher(dir.path(), Duration::ZERO, true);
    let reserver = publisher.stage_reserver();
    // Fragments 1 and 2 closed; fragment 3 is still being written.
    let staged: Vec<_> = (1..=3)
        .map(|id| {
            let path = reserver.reserve_fragment_path(id).unwrap();
            std::fs::write(&path, format!("fragment {id}")).unwrap();
            path
        })
        .collect();
    let keeper = publisher.allocator_handle();
    assert_eq!(keeper.keep_closed(&[1, 2], dir.path()), 2);
    for id in [1, 2] {
        let file = dir.path().join(format!("unpublished-fragment-{id:06}.mp4"));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("fragment {id}")
        );
        assert!(!staged[id as usize - 1].exists(), "the staged copy moved");
    }
    // Asking again, or for a fragment that is not staged, keeps nothing more.
    assert_eq!(keeper.keep_closed(&[1, 9], dir.path()), 0);
    drop(publisher);
    drop(keeper);
    drop(reserver);
    // The fragment that never closed is deleted with its staging folder.
    assert!(!staged[2].exists());
    assert!(!dir.path().join("unpublished-fragment-000003.mp4").exists());
}

#[test]
fn a_retained_name_collision_keeps_both_fragments_and_logs_no_take_path() {
    const TAKE_DIR_ENV: &str = "CUT_TEST_GST_RESCUE_TAKE";
    if let Some(take_dir) = std::env::var_os(TAKE_DIR_ENV) {
        let take_dir = Path::new(&take_dir);
        let publisher = open_publisher(take_dir, Duration::ZERO, true);
        let staged = publisher.stage_reserver().reserve_fragment_path(1).unwrap();
        std::fs::write(&staged, b"new closed fragment").unwrap();
        let retained = take_dir.join("unpublished-fragment-000001.mp4");
        std::fs::write(&retained, b"older retained fragment").unwrap();
        super::keep_what_was_closed(publisher, Vec::new(), &[1], take_dir.to_str().unwrap());
        assert_eq!(
            std::fs::read(&retained).unwrap(),
            b"older retained fragment"
        );
        assert_eq!(std::fs::read(&staged).unwrap(), b"new closed fragment");
        return;
    }

    // Capture actual stderr with libtest's output capture disabled in the child.
    let dir = tempfile::tempdir().unwrap();
    let take_dir = dir.path().join("private-take-log-fixture");
    std::fs::create_dir(&take_dir).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "linux_gst_capture::survival_tests::a_retained_name_collision_keeps_both_fragments_and_logs_no_take_path",
            "--nocapture",
        ])
        .env(TAKE_DIR_ENV, &take_dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    let fixture_path = take_dir.strip_prefix(std::env::temp_dir()).unwrap();
    for component in fixture_path.iter() {
        assert!(
            !stderr.contains(component.to_str().unwrap()),
            "rescue log leaked a take path component: {stderr}"
        );
    }
    assert_eq!(
        stderr.lines().collect::<Vec<_>>(),
        ["fragment=1 kind=AlreadyExists"]
    );
}

#[test]
fn the_publisher_queue_is_bounded_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let publisher = open_publisher(dir.path(), Duration::from_millis(400), false);
    let mut refused = None;
    for id in 0..(PUBLISH_QUEUE_LIMIT as u32 + 4) {
        if let Err(error) = publisher.submit(fragment(id)) {
            refused = Some((id, error));
            break;
        }
    }
    let (id, error) = refused.expect("a stalled worker must not queue without limit");
    assert!(id as usize <= PUBLISH_QUEUE_LIMIT + 2, "refused at {id}");
    assert!(
        error.cause.contains("saved pieces ahead of the disk"),
        "{}",
        error.cause
    );
}

#[test]
fn stop_waits_for_the_checkpoint_worker_only_as_long_as_it_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let publisher = open_publisher(dir.path(), Duration::from_millis(600), false);
    for id in 0..3 {
        publisher.submit(fragment(id)).unwrap();
    }
    let started = Instant::now();
    let error = publisher
        .finish(Duration::from_millis(200))
        .err()
        .expect("a worker still busy at the deadline is reported");
    assert!(started.elapsed() < Duration::from_millis(1_500));
    assert!(error.cause.contains("took longer than"), "{}", error.cause);
}

fn synthetic(
    dir: &Path,
    interval_ms: u64,
    stop: Arc<AtomicBool>,
    readiness: Option<CaptureReadiness>,
) -> Result<super::CaptureOutcome, record_core::RecordError> {
    ManifestOwner::begin(dir, CaptureStart::new("cap-survive", interval_ms)).unwrap();
    let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: dir.to_string_lossy().into_owned(),
        interval_ms,
    }))
    .unwrap();
    capture_continuous(GstContinuousCapture {
        clock: crate::CaptureClock::default(),
        source: GstSource::Synthetic {
            caps: "video/x-raw,framerate=30/1,width=320,height=180".into(),
            props: String::new(),
        },
        raw_path: dir.join("raw.mp4").to_str().unwrap(),
        out_dir: dir.to_str().unwrap(),
        duration_ms: u64::MAX / 4,
        start: Instant::now(),
        stop,
        checkpoints,
        readiness,
        active_preview: None,
        region: None,
        region_validity: None,
        deadlines: Default::default(),
    })
}

#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime"]
fn a_pipeline_error_mid_take_still_closes_and_keeps_the_open_fragment() {
    let dir = tempfile::tempdir().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let readiness = CaptureReadiness::default();
    let timer_ready = readiness.clone();
    let timer_stop = stop.clone();
    let failing = std::thread::spawn(move || {
        wait_for_first_picture(&timer_ready, &timer_stop)?;
        std::thread::sleep(Duration::from_millis(1_500));
        Ok::<_, &'static str>(unsafe {
            sxc_linux_gst_test_post_error(c"the encoder broke".as_ptr())
        })
    });
    // A 15 s interval: at 1.5 s nothing has closed yet, so the open fragment is
    // the whole take so far.
    let result = synthetic(dir.path(), 15_000, stop, Some(readiness));
    assert_eq!(
        failing.join().unwrap().expect("first picture must arrive"),
        1
    );
    let error = result.err().expect("the pipeline error ends the take");
    assert!(error.cause.contains("the encoder broke"), "{}", error.cause);
    let manifest = read_manifest(dir.path()).unwrap();
    assert_eq!(
        manifest.checkpoints.len(),
        1,
        "the open fragment must be closed and published, not lost"
    );
    let file = dir.path().join(&manifest.checkpoints[0].file);
    let media = verify_media("ffmpeg", "ffprobe", &file).unwrap();
    assert!(media.duration_ms >= 1_000, "kept {} ms", media.duration_ms);
}

#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime"]
fn a_size_change_mid_take_ends_the_take_cleanly_with_a_sentence() {
    let dir = tempfile::tempdir().unwrap();
    let resizing = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(2_500));
        unsafe { sxc_linux_gst_test_resize(640, 360) }
    });
    let outcome = synthetic(dir.path(), 15_000, Arc::new(AtomicBool::new(false)), None)
        .expect("a size change ends the take, it does not fail it");
    assert_eq!(resizing.join().unwrap(), 1);
    assert_eq!(outcome.notes.len(), 1, "{:?}", outcome.notes);
    assert!(
        outcome.notes[0].contains("The shared screen changed size."),
        "{}",
        outcome.notes[0]
    );
    assert!(
        (2_000..=4_500).contains(&outcome.ended_ms),
        "ended at {} ms",
        outcome.ended_ms
    );
    // Every closed picture is at the old size and the file is whole.
    let raw = dir.path().join("raw.mp4");
    let owner = outcome.checkpoints.expect("checkpoints returned");
    owner.stitch("ffmpeg", "ffprobe", "raw.mp4").unwrap();
    let coverage = raw_coverage(&raw, 0);
    assert!(coverage.last_pts_ms + 400 >= outcome.ended_ms.saturating_sub(400));
}

#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime"]
fn a_take_without_a_manifest_folder_is_one_whole_file() {
    // The rehearsal take reaches this route with `checkpoint: None`
    // (server/src/screen_record/rehearsal.rs): one file at `raw_path`, no splits.
    let dir = tempfile::tempdir().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopper = stop.clone();
    let readiness = CaptureReadiness::default();
    let timer_ready = readiness.clone();
    let timer = std::thread::spawn(move || {
        wait_for_first_picture(&timer_ready, &stopper)?;
        std::thread::sleep(Duration::from_millis(1_500));
        stopper.store(true, std::sync::atomic::Ordering::Release);
        Ok::<_, &'static str>(())
    });
    let raw = dir.path().join("raw.mp4");
    let outcome = capture_continuous(GstContinuousCapture {
        clock: crate::CaptureClock::default(),
        source: GstSource::Synthetic {
            caps: "video/x-raw,framerate=30/1,width=320,height=180".into(),
            props: String::new(),
        },
        raw_path: raw.to_str().unwrap(),
        out_dir: dir.path().to_str().unwrap(),
        duration_ms: u64::MAX / 4,
        start: Instant::now(),
        stop,
        checkpoints: None,
        readiness: Some(readiness),
        active_preview: None,
        region: None,
        region_validity: None,
        deadlines: Default::default(),
    });
    timer.join().unwrap().expect("first picture must arrive");
    let outcome = outcome.expect("a take without checkpoints still records");
    assert!(outcome.checkpoints.is_none());
    assert!(
        outcome.ended_ms >= 1_000,
        "ended at {} ms",
        outcome.ended_ms
    );
    let media = verify_media("ffmpeg", "ffprobe", &raw).unwrap();
    assert!(media.duration_ms >= 1_000, "{} ms", media.duration_ms);
}

/// The Stop press closes the take's gate before the capture loop notices the
/// stop flag. No picture that arrives in between may enter the take. Here the
/// two are held 2 s apart so the interval is visible.
#[test]
#[ignore = "requires native Linux GStreamer x264/splitmuxsink/videotestsrc runtime"]
fn no_picture_enters_the_take_after_its_gate_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    ManifestOwner::begin(dir.path(), CaptureStart::new("cap-gate", 15_000)).unwrap();
    let checkpoints = Checkpoints::open(Some(&CheckpointConfig {
        manifest_dir: dir.path().to_string_lossy().into_owned(),
        interval_ms: 15_000,
    }))
    .unwrap();
    let owner = crate::PauseStreamCoordinator::new(
        crate::SelectedCaptureStreams::new(false, false, false, false),
        None,
    );
    let (gate, closer) = (owner.pause_gate(), owner.pause_gate_closer());
    let stop = Arc::new(AtomicBool::new(false));
    let press_stop = stop.clone();
    let press = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1_500));
        closer.close_terminal_at(Instant::now());
        std::thread::sleep(Duration::from_millis(2_000));
        press_stop.store(true, std::sync::atomic::Ordering::Release);
    });
    capture_continuous(GstContinuousCapture {
        clock: crate::CaptureClock::new().with_pause_gate(gate),
        source: GstSource::Synthetic {
            caps: "video/x-raw,framerate=30/1,width=320,height=180".into(),
            props: String::new(),
        },
        raw_path: dir.path().join("raw.mp4").to_str().unwrap(),
        out_dir: dir.path().to_str().unwrap(),
        duration_ms: u64::MAX / 4,
        start: Instant::now(),
        stop,
        checkpoints,
        readiness: None,
        active_preview: None,
        region: None,
        region_validity: None,
        deadlines: Default::default(),
    })
    .unwrap();
    press.join().unwrap();
    let manifest = read_manifest(dir.path()).unwrap();
    let mut frames = 0;
    for checkpoint in &manifest.checkpoints {
        let file = dir.path().join(&checkpoint.file);
        frames += verify_media("ffmpeg", "ffprobe", &file)
            .unwrap()
            .decoded_video_frames;
    }
    // Keep libtest's named result on one stdout line under --nocapture.
    eprintln!("frames in the take: {frames}");
    // 1.5 s at 30 fps is 45 pictures; the 2 s after the close would add 60.
    assert!((20..=55).contains(&frames), "{frames} pictures in the take");
}
