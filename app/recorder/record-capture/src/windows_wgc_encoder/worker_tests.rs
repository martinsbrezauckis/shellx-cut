#[test]
fn stalled_worker_close_fails_within_bounded_deadline() -> Result<(), Error> {
    use std::time::Duration;

    let _guard = reaper_test_lock();
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let (reaped_tx, reaped_rx) = std::sync::mpsc::channel::<close::ReaperOutcome>();
    let worker = std::thread::spawn(move || {
        let _ = hold.recv_timeout(Duration::from_secs(15));
        Ok(())
    });
    let (encoder, feed) = encoder_with_fake_worker_and_stage(worker, 0, None, Some(reaped_tx))?;
    let started = Instant::now();
    let result = encoder.finish();
    let elapsed = started.elapsed();
    drop(release);
    let _ = reaped_rx.recv_timeout(Duration::from_secs(5));
    let error = result.expect_err("stalled worker close must fail instead of returning Ok");
    assert!(
        elapsed < Duration::from_secs(13),
        "close took {elapsed:?}; must fail within the close deadline instead of waiting for the stalled worker"
    );
    assert!(
        feed.is_retired(),
        "source feed must still be retired on close timeout"
    );
    assert!(
        error
            .to_string()
            .contains("did not finish closing within ten seconds"),
        "unexpected timeout error: {error}"
    );
    Ok(())
}

#[test]
fn stalled_worker_control_stop_fails_within_bounded_deadline() -> Result<(), Error> {
    use std::time::Duration;

    let _guard = reaper_test_lock();
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let (reaped_tx, reaped_rx) = std::sync::mpsc::channel::<close::ReaperOutcome>();
    let worker = std::thread::spawn(move || {
        let _ = hold.recv_timeout(Duration::from_secs(15));
        Ok(())
    });
    let (encoder, feed) = encoder_with_fake_worker_and_stage(worker, 1, None, Some(reaped_tx))?;
    let started = Instant::now();
    let result = encoder.finish_after_control_stop(Instant::now());
    let elapsed = started.elapsed();
    drop(release);
    let _ = reaped_rx.recv_timeout(Duration::from_secs(5));
    let error = result.expect_err("stalled control stop close must fail instead of returning Ok");
    assert!(
        elapsed < Duration::from_secs(13),
        "control stop close took {elapsed:?}; must fail within the close deadline"
    );
    assert!(
        feed.is_retired(),
        "source feed must still be retired on control stop close timeout"
    );
    assert!(
        error
            .to_string()
            .contains("did not finish closing within ten seconds"),
        "unexpected timeout error: {error}"
    );
    Ok(())
}

#[test]
fn stalled_worker_drop_completes_within_bounded_deadline() -> Result<(), Error> {
    use std::time::Duration;

    let _guard = reaper_test_lock();
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let (reaped_tx, reaped_rx) = std::sync::mpsc::channel::<close::ReaperOutcome>();
    let worker = std::thread::spawn(move || {
        let _ = hold.recv_timeout(Duration::from_secs(15));
        Ok(())
    });
    let (encoder, feed) = encoder_with_fake_worker_and_stage(worker, 1, None, Some(reaped_tx))?;
    let started = Instant::now();
    drop(encoder);
    let elapsed = started.elapsed();
    drop(release);
    let _ = reaped_rx.recv_timeout(Duration::from_secs(5));
    assert!(
        elapsed < Duration::from_secs(13),
        "drop took {elapsed:?}; must stay bounded instead of waiting for the stalled worker"
    );
    assert!(
        feed.is_retired(),
        "source feed must still be retired when dropped on timeout"
    );
    Ok(())
}

#[test]
fn join_worker_bounded_handles_completion_error_panic_and_timeout() {
    use std::time::Duration;
    use windows::Win32::Media::MediaFoundation::MF_E_SINK_NO_SAMPLES_PROCESSED;

    let _guard = reaper_test_lock();
    let join_worker_bounded = |worker, deadline| {
        let (mut encoder, _) = encoder_with_fake_worker_and_stage(worker, 1, None, None).unwrap();
        close::close_with_deadline(&mut encoder, deadline)
    };
    let fast_ok = std::thread::spawn(|| Ok(()));
    assert!(join_worker_bounded(fast_ok, Duration::from_millis(200)).is_ok());

    let empty_err =
        std::thread::spawn(|| Err(windows::core::Error::from(MF_E_SINK_NO_SAMPLES_PROCESSED)));
    let err = join_worker_bounded(empty_err, Duration::from_millis(200)).unwrap_err();
    assert!(
        crate::windows_wgc_empty_segment::close_result(false, err).is_ok(),
        "windows::core::Error must stay intact for empty-segment handling"
    );

    let panicked = std::thread::spawn(|| -> windows::core::Result<()> { panic!("boom") });
    let err = join_worker_bounded(panicked, Duration::from_millis(200)).unwrap_err();
    assert!(err.to_string().contains("WGC transcoder thread panicked"));

    let (release, hold) = std::sync::mpsc::channel::<()>();
    let (done_tx, done_rx) = mpsc::channel();
    let mut stalled = stalled_encoder(hold, done_tx).unwrap();
    let started = Instant::now();
    let err = close::close_with_deadline(&mut stalled, Duration::from_millis(50)).unwrap_err();
    let elapsed = started.elapsed();
    drop(release);
    assert_eq!(
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        close::ReaperOutcome::Ok
    );
    assert!(elapsed < Duration::from_millis(500), "took {elapsed:?}");
    assert!(err
        .to_string()
        .contains("did not finish closing within 50 ms"));
}

#[test]
fn reaper_spawn_failure_precedes_transcode_and_releases_capacity() -> Result<(), Error> {
    let _guard = reaper_test_lock();
    for _ in 0..5 {
        let failed = close::Reaper::start_with(|_| Err(std::io::ErrorKind::WouldBlock.into()));
        let error = failed
            .err()
            .expect("reaper spawn failure must prevent encoder startup");
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    assert!(super::reaper_registry::snapshot().is_empty());
    drop(close::Reaper::start()?);
    Ok(())
}

#[test]
fn second_take_refused_while_stalled_worker_registered_then_admitted_after_exit(
) -> Result<(), Error> {
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use crate::{Capture, ReplayCapture};
    use record_recovery::{PrivateStaging, PrivateStagingGuard};

    let _guard = reaper_test_lock();
    assert!(super::reaper_registry::snapshot().is_empty());
    let root = tempfile::tempdir()?;
    let stage = PrivateStagingGuard::new(PrivateStaging::create_windows_wgc(root.path())?);
    let leaf = stage.path().ok_or("stage leaf")?;
    std::fs::write(&leaf, b"stalled-take-1")?;
    let stage_dir = leaf.parent().ok_or("stage parent")?.to_path_buf();

    let (release, hold) = std::sync::mpsc::channel::<()>();
    let (reaped_tx, reaped_rx) = std::sync::mpsc::channel::<close::ReaperOutcome>();
    let worker = std::thread::spawn(move || {
        let _ = hold.recv_timeout(Duration::from_secs(15));
        Ok(())
    });
    let (encoder, _feed) =
        encoder_with_fake_worker_and_stage(worker, 1, Some(stage.share()), Some(reaped_tx))?;
    let err = encoder
        .finish()
        .expect_err("take 1 stalled worker must time out");
    assert!(err
        .to_string()
        .contains("did not finish closing within ten seconds"));
    drop(stage);

    let active = super::reaper_registry::snapshot();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].stage_leaf.as_ref(), Some(&leaf));
    assert!(super::reaper_registry::reserve_worker_slot().is_none());
    let second_dir = root.path().join("second-take-never-created");
    let cfg = crate::CaptureConfig {
        window: Some("nonexistent-test-window".into()),
        out_dir: second_dir.display().to_string(),
        ..Default::default()
    };
    let refused = crate::live_capture()
        .ok_or("missing Windows live capture")?
        .capture(&cfg, Arc::new(AtomicBool::new(false)))
        .expect_err("second take must be refused while stalled worker is registered");
    assert_eq!(
        refused.code,
        record_core::error_codes::CONFLICT,
        "unexpected code: {refused:?}"
    );
    assert_eq!(refused.message, crate::WGC_REAPER_ACTIVE_MESSAGE);
    assert!(
        refused
            .suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("Wait") && a.contains("restart Cut")),
        "unexpected action: {:?}",
        refused.suggested_action
    );
    assert!(!second_dir.exists());
    assert_eq!(super::reaper_registry::snapshot().len(), 1);

    // Non-WGC ReplayCapture must stay unaffected while a WGC reaper is active.
    let track = record_core::fixtures::generate("click-walkthrough")?;
    let track_path = root.path().join("replay.track.json");
    std::fs::write(&track_path, serde_json::to_vec(&track)?)?;
    let replay_out = ReplayCapture::new(
        track_path.to_string_lossy().to_string(),
        root.path().join("replay.mp4").to_string_lossy().to_string(),
    )
    .capture(
        &crate::CaptureConfig::default(),
        Arc::new(AtomicBool::new(false)),
    )?;
    assert_eq!(replay_out.events.screen_w, track.screen_w);

    drop(release);
    assert_eq!(
        reaped_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "reaper did not finish after release")?,
        close::ReaperOutcome::Ok
    );
    assert!(!leaf.exists());
    assert!(!stage_dir.exists());
    assert!(
        super::reaper_registry::snapshot().is_empty(),
        "registry entry must be removed when its reaper finishes"
    );

    // After the stalled worker ends, a new WGC take is admitted again.
    let after_err = crate::live_capture()
        .ok_or("missing Windows live capture")?
        .capture(&cfg, Arc::new(AtomicBool::new(false)))
        .expect_err("nonexistent test window still fails source resolution after admission");
    assert_ne!(
        after_err.code,
        record_core::error_codes::CONFLICT,
        "next take must no longer be refused by the reaper gate: {after_err:?}"
    );
    let next_encoder = WgcVideoEncoder::new(640, 480, 30, &root.path().join("next-take.mp4"))?;
    let _ = next_encoder.finish();
    Ok(())
}

fn stalled_encoder(
    hold: std::sync::mpsc::Receiver<()>,
    observer: std::sync::mpsc::Sender<close::ReaperOutcome>,
) -> Result<WgcVideoEncoder, Error> {
    let worker = std::thread::spawn(move || {
        let _ = hold.recv_timeout(Duration::from_secs(30));
        Ok(())
    });
    Ok(encoder_with_fake_worker_and_stage(worker, 1, None, Some(observer))?.0)
}

#[test]
fn retired_then_active_encoder_timeouts_are_both_reaped_without_sync_join() -> Result<(), Error> {
    let _guard = reaper_test_lock();
    let until = Instant::now() + Duration::from_secs(30);
    while !super::reaper_registry::snapshot().is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(super::reaper_registry::snapshot().is_empty());
    let deadline = Duration::from_millis(150);
    // One admitted capture: it holds the slot while both of its encoders stall.
    let slot = crate::reserve_windows_screen_capture()?;
    let (release_retired, hold_retired) = std::sync::mpsc::channel::<()>();
    let (release_active, hold_active) = std::sync::mpsc::channel::<()>();
    let (retired_tx, retired_rx) = std::sync::mpsc::channel();
    let (active_tx, active_rx) = std::sync::mpsc::channel();
    let mut retired = stalled_encoder(hold_retired, retired_tx)?;
    let mut active = stalled_encoder(hold_active, active_tx)?;

    // The retired encoder closes on the publisher and times out first.
    let started = Instant::now();
    let first = close::close_with_deadline(&mut retired, deadline).expect_err("retired stalls");
    assert!(first.to_string().contains("did not finish closing"));
    assert_eq!(super::reaper_registry::snapshot().len(), 1);
    // The running capture now refuses to prepare or rotate any further writer.
    let refused = crate::windows_continuous::refuse_when_encoder_stalled()
        .expect_err("no further rotation after the first timeout");
    assert_eq!(refused.message, crate::WGC_REAPER_ACTIVE_MESSAGE);

    // The active encoder then times out on Stop: it still registers (count 2).
    let second = close::close_with_deadline(&mut active, deadline).expect_err("active stalls");
    assert!(second.to_string().contains("did not finish closing"));
    // A synchronous join of the 30 s fake worker would have blocked far longer.
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "close must return at its deadline, not join: {:?}",
        started.elapsed()
    );
    assert_eq!(super::reaper_registry::snapshot().len(), 2);
    assert!(retired_rx.try_recv().is_err() && active_rx.try_recv().is_err());

    // The capture returns; its slot drops. A new capture stays refused until
    // BOTH reapers have ended.
    drop(slot);
    assert!(crate::reserve_windows_screen_capture().is_err());
    drop(release_retired);
    assert_eq!(
        retired_rx.recv_timeout(Duration::from_secs(5)).ok(),
        Some(close::ReaperOutcome::Ok)
    );
    let until = Instant::now() + Duration::from_secs(5);
    while super::reaper_registry::snapshot().len() > 1 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(super::reaper_registry::snapshot().len(), 1);
    assert!(
        crate::reserve_windows_screen_capture().is_err(),
        "still refused while one reaper is alive"
    );
    drop(release_active);
    assert_eq!(
        active_rx.recv_timeout(Duration::from_secs(5)).ok(),
        Some(close::ReaperOutcome::Ok)
    );
    let until = Instant::now() + Duration::from_secs(5);
    while super::reaper_registry::is_busy() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(crate::reserve_windows_screen_capture().is_ok());
    Ok(())
}

#[test]
fn no_rotation_gate_while_idle_and_fixed_failure_while_stalled() -> Result<(), Error> {
    let _guard = reaper_test_lock();
    let until = Instant::now() + Duration::from_secs(30);
    while super::reaper_registry::is_busy() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    crate::windows_continuous::refuse_when_encoder_stalled()?;
    let entry = super::reaper_registry::reserve_worker_slot()
        .unwrap()
        .register_timeout(None);
    let refused = crate::windows_continuous::refuse_when_encoder_stalled().unwrap_err();
    assert_eq!(refused.code, record_core::error_codes::CONFLICT);
    drop(entry);
    crate::windows_continuous::refuse_when_encoder_stalled()?;
    Ok(())
}
