//! Preview/record count differences never relax track or span reconciliation.

use super::*;

fn take4_totals() -> (MeasuredMp4, timescale::VideoTrackTiming) {
    // Only the aggregate values are recorded facts. No decoded edge timestamps
    // or preview sample identities survived the original failure. The 1000-tick
    // final delta and absence of edit/reorder tables below are synthetic test
    // inputs, not measurements of the absent take-4 MP4.
    (
        MeasuredMp4 {
            width: 640,
            height: 480,
            fps_num: 5_000_000,
            fps_den: 49_061,
            frame_count: 1_038,
            duration_hns: 101_850_999,
            duration_ticks: Some(305_553),
            final_pts_duration_ticks: None,
            reader_subtype: None,
            edges: DecodedTimingEdges::default(),
        },
        timescale::VideoTrackTiming {
            timescale: 30_000,
            has_ctts: false,
            has_elst: false,
            stts_samples: 1_038,
            stts_total_ticks: 305_553,
            last_stts_delta: 1_000,
        },
    )
}

#[test]
fn take4_totals_admit_the_saved_count_and_report_one_fewer_picture() {
    let (measured, track) = take4_totals();
    assert!(clock::span_matches(101_851_247, 305_553, 30_000));
    let note = verify_native_span(&measured, 101_851_247, 1_039, &track).unwrap();
    assert_eq!(measured.frame_count, 1_038);
    assert_eq!(measured.duration_hns, 101_850_999);
    assert_eq!(note.as_deref(), Some("The camera file holds 1 picture fewer than the camera delivered to the preview; its timing is unchanged."));
}

#[test]
fn exact_count_and_adjacent_ticks_still_pass_without_a_new_tolerance() {
    let (measured, track) = take4_totals();
    assert!(verify_native_span(&measured, 101_851_247, 1_038, &track)
        .unwrap()
        .is_none());
}

#[test]
fn counts_above_the_bound_and_different_clock_spans_still_refuse() {
    let (measured, track) = take4_totals();
    for (expected_hns, expected_count) in [
        (101_851_247, 1_044),
        (101_851_247, 1_045),
        (101_851_247, 1_032),
        (101_851_247 + 98_122, 1_038),
        (101_851_247 - 98_122, 1_038),
    ] {
        let error =
            verify_native_span(&measured, expected_hns, expected_count, &track).unwrap_err();
        assert_eq!(error.message, "finalize Windows camera output");
        assert!(error.cause.starts_with(
            "decoded final-file sample-end span differs from the accepted native 100-nanosecond span;"
        ));
    }
}

#[test]
fn one_surplus_picture_is_admitted_with_a_truthful_note() {
    let (measured, track) = take4_totals();
    let note = verify_native_span(&measured, 101_851_247, 1_037, &track).unwrap();
    assert_eq!(note.as_deref(), Some("The camera file holds 1 picture more than the camera delivered to the preview; its timing is unchanged."));
}

#[test]
fn the_half_percent_bound_is_symmetric_and_keeps_a_minimum_of_one() {
    let (mut measured, mut track) = take4_totals();
    for (preview, saved, admitted) in [
        (1, 2, true),
        (1, 3, false),
        (200, 201, true),
        (200, 202, false),
        (400, 398, true),
        (400, 402, true),
        (400, 403, false),
        (1_039, 1_034, true),
        (1_039, 1_044, true),
        (1_039, 1_033, false),
        (1_039, 1_045, false),
        (1_254, 1_250, true),
        (0, 1, false),
        (1, 0, false),
    ] {
        measured.frame_count = saved;
        track.stts_samples = saved;
        assert_eq!(
            verify_native_span(&measured, 101_851_247, preview, &track).is_ok(),
            admitted,
            "preview={preview} saved={saved}"
        );
    }
}

#[test]
fn an_inconsistent_track_table_still_refuses_before_count_admission() {
    let (measured, mut track) = take4_totals();
    track.stts_samples = 1_039;
    let error = clock::reconcile_track_span(
        clock::MeasuredTrackSpan {
            frame_count: measured.frame_count,
            duration_hns: measured.duration_hns,
            duration_ticks: measured.duration_ticks,
            final_pts_duration_ticks: Some(1_000),
        },
        &track,
    )
    .unwrap_err();
    assert!(error.starts_with("container sample count differs from decoded frames;"));
}

#[test]
fn refusal_retains_reader_order_edges_and_container_tail_facts() {
    let (mut measured, track) = take4_totals();
    // Synthetic edge values test diagnostic retention, not a reproduction of
    // the absent take-4 MP4 or evidence about where its picture went.
    for sample in [
        (0, 98_000),
        (98_000, 98_333),
        (196_333, 98_000),
        (294_333, 333_333),
    ] {
        measured.edges.observe(sample.0, sample.1);
    }
    let error = verify_native_span(&measured, 101_851_247, 1_044, &track).unwrap_err();
    assert!(error.cause.contains("first: Some((0, 98000))"));
    assert!(error.cause.contains("penultimate: Some((196333, 98000))"));
    assert!(error.cause.contains("last: Some((294333, 333333))"));
    assert!(error
        .cause
        .contains("last_stts_delta=1000; has_ctts=false; has_elst=false"));
}

#[test]
fn native_file_admission_keeps_saved_facts_and_returns_the_note() {
    // A dedicated thread owns COM initialization; this uses a generated file,
    // never a camera, desktop, device prompt, or the person's recordings.
    std::thread::spawn(|| {
        use std::os::windows::process::CommandExt;
        use windows::Win32::Media::MediaFoundation::{
            MFShutdown, MFStartup, MFSTARTUP_FULL, MF_VERSION,
        };
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

        struct NativeScope;
        impl Drop for NativeScope {
            fn drop(&mut self) {
                // SAFETY: paired successful initialization on this thread;
                // every reader/stream/stage has already left its scope.
                unsafe {
                    let _ = MFShutdown();
                    CoUninitialize();
                }
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let fixture = temp.path().join("fixture.mp4");
        let ffmpeg = std::env::var_os("SHELLX_RECORD_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
        let output = std::process::Command::new(ffmpeg)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=s=32x32:r=30:d=1",
                "-an",
                "-c:v",
                "libx264",
                "-threads",
                "1",
                "-bf",
                "0",
                "-video_track_timescale",
                "30000",
            ])
            .arg(&fixture)
            .output()
            .expect("ffmpeg must be available for native media tests");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        // SAFETY: the dedicated thread has no other COM apartment owner.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        // SAFETY: this lease outlives all MF objects below.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap() };
        let _native = NativeScope;
        std::fs::create_dir(temp.path().join("camera")).unwrap();
        let (stream, writer, stage) = super::super::reserve_windows_no_replace_output(
            temp.path(),
            "camera_timing_test".into(),
            "camera/timing.mp4".into(),
        )
        .unwrap();
        // SAFETY: this test owns the output aliases and closes them before
        // copying fixture bytes through a duplicate of the retained leaf.
        unsafe { stream.Close().unwrap() };
        drop(stream);
        drop(writer);
        {
            let mut destination = stage.duplicate_file().unwrap();
            destination.seek(SeekFrom::Start(0)).unwrap();
            std::io::copy(&mut std::fs::File::open(fixture).unwrap(), &mut destination).unwrap();
            destination.sync_all().unwrap();
        }
        let (seal, duration, note) = finalize_windows_no_replace(stage, 10_000_000, 31).unwrap();
        assert_eq!(seal.media().frame_count, 30);
        assert_eq!(u128::from(seal.media().duration_ms), duration.as_millis());
        assert_eq!(note.as_deref(), Some("The camera file holds 1 picture fewer than the camera delivered to the preview; its timing is unchanged."));
        let path = temp.path().join("camera/timing.mp4");
        assert!(path.exists());
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        // Windows-only cleanup of this generated, owned fixture.
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(path, permissions).unwrap();
    })
    .join()
    .unwrap();
}

#[test]
fn refused_finalization_keeps_unsealed_camera_leaf_on_disk() {
    std::thread::spawn(|| {
        use std::os::windows::process::CommandExt;
        use windows::Win32::Media::MediaFoundation::{
            MFShutdown, MFStartup, MFSTARTUP_FULL, MF_VERSION,
        };
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

        struct NativeScope;
        impl Drop for NativeScope {
            fn drop(&mut self) {
                unsafe {
                    let _ = MFShutdown();
                    CoUninitialize();
                }
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let fixture = temp.path().join("fixture.mp4");
        let ffmpeg = std::env::var_os("SHELLX_RECORD_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
        let output = std::process::Command::new(ffmpeg)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=s=32x32:r=30:d=1",
                "-an",
                "-c:v",
                "libx264",
                "-threads",
                "1",
                "-bf",
                "0",
                "-video_track_timescale",
                "30000",
            ])
            .arg(&fixture)
            .output()
            .expect("ffmpeg must be available for native media tests");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let expected_bytes = std::fs::read(&fixture).unwrap();

        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap() };
        let _native = NativeScope;
        std::fs::create_dir(temp.path().join("camera")).unwrap();
        let (stream, writer, stage) = super::super::reserve_windows_no_replace_output(
            temp.path(),
            "camera_refused_test".into(),
            "camera/refused.mp4".into(),
        )
        .unwrap();
        unsafe { stream.Close().unwrap() };
        drop(stream);
        drop(writer);
        {
            let mut destination = stage.duplicate_file().unwrap();
            destination.seek(SeekFrom::Start(0)).unwrap();
            std::io::copy(
                &mut std::fs::File::open(&fixture).unwrap(),
                &mut destination,
            )
            .unwrap();
            destination.sync_all().unwrap();
        }

        // Refuse finalization because preview delivered 100 frames vs 30 saved.
        let err = finalize_windows_no_replace(stage, 10_000_000, 100).unwrap_err();
        assert_eq!(err.message, "finalize Windows camera output");

        let path = temp.path().join("camera/refused.mp4");
        assert!(
            path.is_file(),
            "refused camera file {} must be kept for Recover",
            path.display()
        );
        assert_eq!(std::fs::read(&path).unwrap(), expected_bytes);
    })
    .join()
    .unwrap();
}
