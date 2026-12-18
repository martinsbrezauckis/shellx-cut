fn fake_media_tools(dir: &Path) -> (String, String) {
    let ffmpeg = dir.join("ffmpeg.cmd");
    let ffprobe = dir.join("ffprobe.cmd");
    std::fs::write(
        &ffmpeg,
        "@echo off\r\nset last=\r\n:next\r\nif \"%~1\"==\"\" goto done\r\nset \"last=%~1\"\r\nshift\r\ngoto next\r\n:done\r\nif \"%last%\"==\"-\" (\r\necho frame=1\r\necho progress=end\r\nexit /b 0\r\n)\r\n>\"%last%\" <nul set /p =checkpoint\r\nexit /b 0\r\n",
    )
    .unwrap();
    std::fs::write(
        &ffprobe,
        "@echo off\r\necho {\"format\":{\"duration\":\"1.000\"},\"streams\":[{\"codec_type\":\"video\",\"nb_read_frames\":\"1\"}]}\r\n",
    )
    .unwrap();
    (ffmpeg.display().to_string(), ffprobe.display().to_string())
}

#[test]
fn timed_out_close_reaps_late_worker_result_and_cleans_stage_only_after_exit() -> Result<(), Error>
{
    use std::io::Write;
    use std::time::Duration;

    use crate::checkpoint::Checkpoints;
    use crate::windows_checkpoint_worker::{BackgroundWindowsPublisher, RetiredPart, WriterStage};
    use crate::windows_wgc_timing::WgcTimingRecorder;
    use crate::CheckpointConfig;
    use record_recovery::{
        read_manifest, recover_interrupted, CaptureStart, ManifestOwner, OwnerState,
        PrivateStaging, PrivateStagingGuard, RecoveryState,
    };

    let _guard = reaper_test_lock();
    let slot = crate::reserve_windows_screen_capture()?;
    let root = tempfile::tempdir()?;
    let tools_dir = tempfile::tempdir()?;
    let (ffmpeg, ffprobe) = fake_media_tools(tools_dir.path());

    ManifestOwner::begin(root.path(), CaptureStart::new("cap-reap-same-root", 15_000))?;
    let config = CheckpointConfig {
        manifest_dir: root.path().to_string_lossy().into_owned(),
        interval_ms: 15_000,
    };
    let mut checkpoints = Checkpoints::open(Some(&config))?.ok_or("missing checkpoints")?;
    let initial = checkpoints.begin_windows_wgc(0)?;
    let (publisher, initial_path) =
        BackgroundWindowsPublisher::start(checkpoints, initial, ffmpeg.clone(), ffprobe.clone())?;
    std::fs::write(&initial_path, b"segment-0")?;
    let timing0 = WgcTimingRecorder::new(Instant::now(), 30, &initial_path);
    publisher
        .try_retire(RetiredPart {
            stage: WriterStage::Journal,
            reserved_start_ms: 0,
            media_start_ms: Some(0),
            end_ms: 1_000,
            boundary_at: Instant::now(),
            next_start_ms: Some(1_000),
            next_media_start: Some(Box::new(|| Some(1_000))),
            timing: timing0,
            close_writer: Box::new(|| Ok(())),
        })
        .map_err(|(err, _)| err.cause)?;

    let stage = PrivateStagingGuard::new(PrivateStaging::create_windows_wgc(root.path())?);
    let leaf = stage.path().ok_or("stage leaf")?;
    let stage_dir = leaf.parent().ok_or("stage parent")?.to_path_buf();
    let (opened_tx, opened_rx) = std::sync::mpsc::channel::<()>();
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let (finished_tx, finished_rx) = std::sync::mpsc::channel::<()>();
    let (reaped_tx, reaped_rx) = std::sync::mpsc::channel::<close::ReaperOutcome>();
    let worker_leaf = leaf.clone();
    let worker = std::thread::spawn(move || {
        let mut file = std::fs::File::create(&worker_leaf)
            .map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let _ = opened_tx.send(());
        let _ = hold.recv_timeout(Duration::from_secs(60));
        let _ = file.write_all(b"late-mf-bytes");
        let _ = file.flush();
        drop(file);
        let _ = finished_tx.send(());
        Ok(())
    });
    opened_rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "stalled worker did not open stage leaf")?;

    let (encoder, feed) =
        encoder_with_fake_worker_and_stage(worker, 1, Some(stage.share()), Some(reaped_tx))?;
    let (closing_tx, closing_rx) = mpsc::channel();
    let timing1 = WgcTimingRecorder::new(Instant::now(), 30, &leaf);
    let mut part1 = Some(RetiredPart {
        stage: WriterStage::Private(stage),
        reserved_start_ms: 1_000,
        media_start_ms: Some(1_000),
        end_ms: 2_000,
        boundary_at: Instant::now(),
        next_start_ms: Some(2_000),
        next_media_start: None,
        timing: timing1,
        close_writer: Box::new(move || {
            let _ = closing_tx.send(());
            encoder.finish().map_err(|cause| {
                record_core::RecordError::new("capture", "close", cause.to_string())
            })
        }),
    });
    let queue_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match publisher.try_retire(part1.take().unwrap()) {
            Ok(()) => break,
            Err((err, returned)) => {
                if err.cause == "Windows checkpoint writer queue is full"
                    && Instant::now() < queue_deadline
                {
                    part1 = Some(*returned);
                    std::thread::sleep(Duration::from_millis(5));
                } else {
                    return Err(err.cause.into());
                }
            }
        }
    }

    // Part 1 is closing on the publisher. Queue another retired writer,
    // start Stop on the active one and leave its successor prepared. All
    // four have to remain owned even if each one hits its deadline.
    closing_rx.recv_timeout(Duration::from_secs(5))?;
    let started = Instant::now();
    let mut pending = Vec::new();
    let mut stalled = || -> Result<_, Error> {
        let stage = PrivateStagingGuard::new(PrivateStaging::create_windows_wgc(root.path())?);
        let path = stage.path().ok_or("stage leaf")?;
        std::fs::write(&path, b"in-flight-wgc-bytes")?;
        let (release, hold) = mpsc::channel::<()>();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = hold.recv_timeout(Duration::from_secs(60));
            Ok(())
        });
        let (encoder, feed) =
            encoder_with_fake_worker_and_stage(worker, 1, Some(stage.share()), Some(tx))?;
        let timing = WgcTimingRecorder::new(Instant::now(), 30, &path);
        pending.push((path, release, rx, feed));
        Ok((encoder, stage, timing))
    };
    let (mut queued, queued_stage, timing) = stalled()?;
    publisher
        .try_retire(RetiredPart {
            stage: WriterStage::Private(queued_stage),
            reserved_start_ms: 2_000,
            media_start_ms: Some(2_000),
            end_ms: 3_000,
            boundary_at: Instant::now(),
            next_start_ms: Some(3_000),
            next_media_start: None,
            timing,
            close_writer: Box::new(move || {
                close::close_with_deadline(&mut queued, Duration::from_millis(100)).map_err(
                    |cause| record_core::RecordError::new("capture", "close", cause.to_string()),
                )
            }),
        })
        .map_err(|(err, _)| err.cause)?;
    let (active, active_stage, _) = stalled()?;
    let prepared = stalled()?;
    let denied_path = root.path().join("no-fifth-writer.mp4");
    assert!(WgcVideoEncoder::new(640, 480, 30, &denied_path).is_err());
    assert!(!denied_path.exists());

    let stop = active
        .finish_after_control_stop(Instant::now())
        .unwrap_err();
    assert!(stop.to_string().contains("within ten seconds"));
    drop(active_stage);
    let Err(error) = publisher.finish() else {
        panic!("stalled worker close must fail publication");
    };
    // The prepared encoder closes on Drop after control and publisher.
    let drop_started = Instant::now();
    drop(prepared);
    let drop_elapsed = drop_started.elapsed();
    assert!(drop_elapsed < Duration::from_secs(13));
    eprintln!(
        "four stalled writers: Stop and publisher {:?}, prepared Drop {:?}",
        drop_started.duration_since(started),
        drop_elapsed
    );
    drop(slot);
    assert_eq!(super::reaper_registry::snapshot().len(), 4);
    assert!(crate::reserve_windows_screen_capture().is_err());
    assert!(crate::windows_wgc_encoder::writer_swap_guard().is_none());
    let elapsed = drop_started.duration_since(started);
    assert!(
        elapsed < Duration::from_secs(13),
        "close took {elapsed:?}; must fail within close deadline"
    );
    assert!(
        error
            .cause
            .contains("did not finish closing within ten seconds"),
        "unexpected close error: {}",
        error.cause
    );
    assert!(feed.is_retired(), "source feed must retire on timeout");
    assert!(
        leaf.exists(),
        "private stage leaf must stay owned until late worker exits"
    );
    assert!(
        root.path().join("checkpoints/segment-000000.mp4").is_file(),
        "earlier finalized segment 0 must remain published on the same take root"
    );
    assert!(
        !root.path().join("checkpoints/segment-000001.mp4").exists(),
        "timed-out segment 1 must never be published"
    );

    let recovered = recover_interrupted(root.path(), &ffmpeg, &ffprobe, OwnerState::Dead)?
        .ok_or("expected interrupted recovery result on the same take root")?;
    assert_eq!(recovered.receipt.state, RecoveryState::Recovered);
    assert_eq!(recovered.receipt.recovered_segments, 1);
    assert_eq!(recovered.receipt.lost_tail_ms, None);
    assert!(root.path().join("recovered.mp4").is_file());
    assert!(
        leaf.exists(),
        "recovery on the same take root must ignore the open failed segment owned by the reaper"
    );

    assert!(reaped_rx.try_recv().is_err());
    for (path, _, rx, feed) in &pending {
        assert!(feed.is_retired() && path.exists() && rx.try_recv().is_err());
    }

    drop(release);
    finished_rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "late worker did not finish after release")?;
    assert_eq!(
        reaped_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "reaper did not consume late worker result")?,
        close::ReaperOutcome::Ok
    );
    assert!(
        !leaf.exists(),
        "reaper must delete the private stage leaf after joining the late worker"
    );
    assert!(
        !stage_dir.exists(),
        "reaper must clean the private stage directory after joining the late worker"
    );
    assert!(root.path().join("recovered.mp4").is_file());
    assert!(!root.path().join("checkpoints/segment-000001.mp4").exists());
    for (path, release, rx, _) in pending {
        assert!(crate::reserve_windows_screen_capture().is_err());
        drop(release);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5))?,
            close::ReaperOutcome::Ok
        );
        assert!(!path.exists());
    }
    assert!(crate::reserve_windows_screen_capture().is_ok());
    assert_eq!(read_manifest(root.path())?.checkpoints.len(), 1);
    Ok(())
}

#[test]
fn journal_stage_drop_does_not_delete_leaf_before_late_error_reap() -> Result<(), Error> {
    use std::time::Duration;
    use windows::Win32::Foundation::E_FAIL;

    use record_recovery::{CaptureStart, ManifestOwner};

    let _guard = reaper_test_lock();
    let root = tempfile::tempdir()?;
    let mut owner = ManifestOwner::begin(root.path(), CaptureStart::new("cap-reap-j", 15_000))?;
    let leaf = owner.begin_windows_wgc_segment(0, 0)?;
    let stage_dir = leaf.parent().ok_or("stage parent")?.to_path_buf();
    let shared_stage = owner.active_staging().ok_or("missing active staging")?;
    std::fs::write(&leaf, b"in-flight-journal-bytes")?;

    let (release, hold) = std::sync::mpsc::channel::<()>();
    let (reaped_tx, reaped_rx) = std::sync::mpsc::channel::<close::ReaperOutcome>();
    let worker = std::thread::spawn(move || {
        let _ = hold.recv_timeout(Duration::from_secs(15));
        Err(windows::core::Error::from(E_FAIL))
    });
    let (encoder, feed) =
        encoder_with_fake_worker_and_stage(worker, 1, Some(shared_stage), Some(reaped_tx))?;
    let error = encoder
        .finish()
        .expect_err("stalled journal encoder close must time out");
    assert!(error
        .to_string()
        .contains("did not finish closing within ten seconds"));
    assert!(feed.is_retired());
    drop(owner);
    assert!(
        leaf.exists(),
        "dropping ManifestOwner must not delete the leaf while the reaper owns the writer"
    );
    assert!(reaped_rx.try_recv().is_err());

    drop(release);
    assert_eq!(
        reaped_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "reaper did not consume late error")?,
        close::ReaperOutcome::Error(E_FAIL.0 as u32)
    );
    assert!(!leaf.exists());
    assert!(!stage_dir.exists());
    Ok(())
}

#[test]
fn never_completing_worker_keeps_stage_ownership_until_exit_and_publishes_nothing(
) -> Result<(), Error> {
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    use record_recovery::{PrivateStaging, PrivateStagingGuard};

    if run_wgc_reaper_test_in_child(
        "windows_wgc_encoder::tests::never_completing_worker_keeps_stage_ownership_until_exit_and_publishes_nothing",
    ) {
        return Ok(());
    }

    let root = tempfile::tempdir()?;
    let stage = PrivateStagingGuard::new(PrivateStaging::create_windows_wgc(root.path())?);
    let leaf = stage.path().ok_or("stage leaf")?;
    std::fs::write(&leaf, b"in-flight-wgc-bytes")?;

    let (release, hold) = std::sync::mpsc::channel::<()>();
    std::mem::forget(release);
    let (reaped_tx, reaped_rx) = std::sync::mpsc::channel::<close::ReaperOutcome>();
    let worker = std::thread::spawn(move || {
        let _ = hold.recv();
        Ok(())
    });
    let (encoder, feed) =
        encoder_with_fake_worker_and_stage(worker, 1, Some(stage.share()), Some(reaped_tx))?;
    let started = Instant::now();
    let error = encoder
        .finish()
        .expect_err("never-completing worker close must time out");
    let elapsed = started.elapsed();
    drop(stage);
    std::thread::sleep(Duration::from_millis(50));

    assert!(elapsed < Duration::from_secs(13), "close took {elapsed:?}");
    assert!(
        error
            .to_string()
            .contains("did not finish closing within ten seconds"),
        "unexpected timeout error: {error}"
    );
    assert!(feed.is_retired());
    assert!(
        reaped_rx.try_recv().is_err(),
        "reaper must stay blocked waiting on the never-completing worker"
    );
    assert!(
        leaf.exists(),
        "Drop must not delete the private stage leaf while the reaper owns the stalled worker"
    );
    assert!(!root.path().join("checkpoints/segment-000000.mp4").exists());

    // Second take while the never-ending worker from take 1 is still alive
    // must be refused before creating any capture directory or native object.
    let second_dir = root.path().join("second-take-never-created");
    let cfg = crate::CaptureConfig {
        window: Some("nonexistent-test-window".into()),
        out_dir: second_dir.display().to_string(),
        ..Default::default()
    };
    let err = crate::live_capture()
        .ok_or("missing Windows live capture")?
        .capture(&cfg, Arc::new(AtomicBool::new(false)))
        .expect_err("second take must be refused while never-completing worker is alive");
    assert_eq!(err.code, "conflict", "unexpected refusal code: {err:?}");
    assert_eq!(
        err.message,
        "The earlier recording is still finishing in the background."
    );
    assert!(!second_dir.exists());
    assert!(leaf.exists());
    assert!(reaped_rx.try_recv().is_err());
    Ok(())
}
