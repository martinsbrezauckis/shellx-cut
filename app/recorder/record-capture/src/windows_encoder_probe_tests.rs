use super::*;

#[test]
fn region_preflight_prepares_crop_instead_of_parent_without_capturing_a_display() {
    let crop = crate::CaptureRegion::new(160, 120, 640, 360, 3840, 2160).unwrap();
    let ready = prepare_region_crop(crop, 60, |width, height, fps| {
        assert_eq!((width, height, fps), (640, 360, 60));
        Ok(())
    });
    assert!(ready.ready);
    assert_eq!((ready.width, ready.height), (Some(640), Some(360)));
}

#[test]
#[ignore = "requires Windows D3D/MF; run in native gate"]
fn this_pc_can_prepare_a_screen_recording_writer_at_common_sizes() {
    // A PC without an HEVC encoder must still pass through H.264.
    for (width, height, fps) in [(640, 480, 30), (1920, 1080, 60), (2560, 1440, 30)] {
        let setup = std::thread::spawn(move || prepare(width, height, fps))
            .join()
            .expect("probe thread");
        assert!(setup.is_ok(), "{width}x{height}@{fps}: {setup:?}");
    }
}

#[test]
#[ignore = "requires Windows D3D/MF; run in native gate"]
fn a_size_no_encoder_accepts_keeps_the_plain_refusal() {
    // 16384x16384 is beyond both the H.264 and the HEVC encoder limits.
    let setup = std::thread::spawn(|| prepare(16384, 16384, 30).map(|_| ()))
        .join()
        .expect("probe thread");
    let refusal = VideoEncoderReadiness::from_setup(16384, 16384, 30, setup)
        .ensure_ready()
        .unwrap_err();
    assert_eq!(refusal.code, crate::VIDEO_ENCODER_UNAVAILABLE);
    assert_eq!(refusal.message, crate::VIDEO_ENCODER_MESSAGE);
}

#[test]
#[ignore = "requires Windows D3D/MF; run in native gate"]
fn a_slow_hevc_preparation_gives_the_check_and_the_writer_the_same_codec(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use crate::windows_wgc_encoder::WgcVideoEncoder;
    use crate::windows_wgc_encoder_setup::{PREPARE_LIMIT, SLOW};

    crate::windows_runtime::pin_process_mta()?;
    let root = tempfile::tempdir()?;
    for (slow, name) in [(false, "quick"), (true, "slow")] {
        // The slow HEVC preparation would finish two seconds after the limit.
        SLOW.set(slow.then(|| {
            let hold = PREPARE_LIMIT + std::time::Duration::from_secs(2);
            (WriterCodec::Hevc, hold)
        }));
        let checked = prepare(640, 480, 30)?;
        let writer = WgcVideoEncoder::new(640, 480, 30, &root.path().join(name))?;
        let written = writer.codec;
        eprintln!("{name}: check={checked:?} writer={written:?}");
        assert_eq!(checked, written, "{name}");
        if slow {
            assert_eq!(written, WriterCodec::H264);
        }
        writer.finish()?;
    }
    SLOW.set(None);
    Ok(())
}
