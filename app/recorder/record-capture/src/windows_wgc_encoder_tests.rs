use super::*;
use crate::video_encoder::WriterCodec;
use crate::windows_wgc_encoder_profile::{input_descriptor, output_profile};
use std::time::Duration;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_TEXTURE2D_DESC};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11SurfaceFromDXGISurface;

/// A surface in the pixel order the capture delivers, dark blue-green.
fn solid_surface(width: u32, height: u32) -> Result<IDirect3DSurface, Error> {
    colored_surface(width, height, [0.0, 0.2, 0.4, 1.0])
}

fn colored_surface(width: u32, height: u32, rgba: [f32; 4]) -> Result<IDirect3DSurface, Error> {
    let (device, context) = windows_capture::d3d11::create_d3d_device()?;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: crate::windows_wgc_encoder_profile::CAPTURE_TEXTURE_FORMAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    };
    let mut texture = None;
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
        let texture = texture.ok_or_else(windows::core::Error::empty)?;
        let mut view = None;
        device.CreateRenderTargetView(&texture, None, Some(&mut view))?;
        context.ClearRenderTargetView(&view.ok_or_else(windows::core::Error::empty)?, &rgba);
        context.Flush();
        let dxgi: IDXGISurface = texture.cast()?;
        Ok(CreateDirect3D11SurfaceFromDXGISurface(&dxgi)?.cast()?)
    }
}

#[test]
fn uncompressed_descriptor_and_output_profiles_use_requested_rate() -> Result<(), Error> {
    crate::windows_runtime::pin_process_mta()?;
    for fps in [24, 25, 30, 60] {
        let descriptor = input_descriptor(1920, 1080, fps)?;
        for codec in [WriterCodec::Hevc, WriterCodec::H264] {
            let profile = output_profile(1920, 1080, fps, codec)?;
            for properties in [descriptor.EncodingProperties()?, profile.Video()?] {
                assert_eq!(properties.FrameRate()?.Numerator()?, fps);
                assert_eq!(properties.FrameRate()?.Denominator()?, 1);
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF and SHELLX_RECORD_FFMPEG/FFPROBE; run in native gate"]
fn one_frame_static_stop_produces_playable_duration() -> Result<(), Error> {
    use std::time::Duration;

    crate::windows_runtime::pin_process_mta()?;
    let ffmpeg = std::env::var("SHELLX_RECORD_FFMPEG")?;
    let ffprobe = std::env::var("SHELLX_RECORD_FFPROBE")?;
    let root = tempfile::tempdir()?;
    let path = root.path().join("static.mp4");
    let mut encoder = WgcVideoEncoder::new(640, 480, 30, &path)?;
    let stop_at = Instant::now();
    // Inject the actual two observation instants into the native media
    // path, while avoiding a 15-second wall-clock wait in the test.
    encoder.send_snapshot(
        solid_surface(640, 480)?,
        5_112_895_216_850,
        stop_at - Duration::from_secs(15),
    )?;
    assert_eq!(encoder.finish_after_control_stop(stop_at)?, Some(15_000));
    let media = record_recovery::verify_media(&ffmpeg, &ffprobe, &path)?;
    assert!(media.duration_ms >= 14_500 && media.duration_ms <= 15_500);
    assert!(media.decoded_video_frames >= 1);
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF and SHELLX_RECORD_FFMPEG/FFPROBE; run in native gate"]
fn sparse_native_frames_hold_only_until_owned_stop() -> Result<(), Error> {
    use std::time::Duration;

    crate::windows_runtime::pin_process_mta()?;
    let ffmpeg = std::env::var("SHELLX_RECORD_FFMPEG")?;
    let ffprobe = std::env::var("SHELLX_RECORD_FFPROBE")?;
    let root = tempfile::tempdir()?;
    let path = root.path().join("sparse.mp4");
    let surface = solid_surface(640, 480)?;
    let mut encoder = WgcVideoEncoder::new(640, 480, 30, &path)?;
    let stop_at = Instant::now();
    let first_at = stop_at - Duration::from_secs(3);
    encoder.send_snapshot(surface.clone(), 1_000_000, first_at)?;
    encoder.send_snapshot(surface, 11_000_000, first_at + Duration::from_secs(1))?;
    assert_eq!(encoder.finish_after_control_stop(stop_at)?, Some(2_000));
    let media = record_recovery::verify_media(&ffmpeg, &ffprobe, &path)?;
    assert!(media.duration_ms >= 2_500 && media.duration_ms <= 3_500);
    assert!(media.decoded_video_frames >= 2);
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF and SHELLX_RECORD_FFMPEG/FFPROBE; run in native gate"]
fn unowned_close_cannot_claim_a_static_hold() -> Result<(), Error> {
    use std::time::Duration;

    crate::windows_runtime::pin_process_mta()?;
    let ffmpeg = std::env::var("SHELLX_RECORD_FFMPEG")?;
    let ffprobe = std::env::var("SHELLX_RECORD_FFPROBE")?;
    let root = tempfile::tempdir()?;
    let path = root.path().join("unowned.mp4");
    let mut encoder = WgcVideoEncoder::new(640, 480, 30, &path)?;
    encoder.send_snapshot(
        solid_surface(640, 480)?,
        1_000_000,
        Instant::now() - Duration::from_secs(15),
    )?;
    // on_closed and failed native Stop take this ordinary close path.
    // Even though the observation is old, it must not append a 15s sample.
    let _ = encoder.finish();
    if let Ok(media) = record_recovery::verify_media(&ffmpeg, &ffprobe, &path) {
        assert!(media.duration_ms < 1_000);
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF and SHELLX_RECORD_FFMPEG/FFPROBE; run in native gate"]
fn normal_cadence_stop_needs_no_extra_queued_sample() -> Result<(), Error> {
    use std::time::Duration;

    crate::windows_runtime::pin_process_mta()?;
    let ffmpeg = std::env::var("SHELLX_RECORD_FFMPEG")?;
    let ffprobe = std::env::var("SHELLX_RECORD_FFPROBE")?;
    let root = tempfile::tempdir()?;
    let path = root.path().join("normal-cadence.mp4");
    let mut encoder = WgcVideoEncoder::new(640, 480, 30, &path)?;
    let stop_at = Instant::now();
    let surface = solid_surface(640, 480)?;
    encoder.send_snapshot(
        surface.clone(),
        1_000_000,
        stop_at - Duration::from_micros(34_333),
    )?;
    encoder.send_snapshot(surface, 1_333_333, stop_at - Duration::from_millis(1))?;
    assert_eq!(encoder.finish_after_control_stop(stop_at)?, None);
    let media = record_recovery::verify_media(&ffmpeg, &ffprobe, &path)?;
    assert!(media.duration_ms > 0 && media.duration_ms < 1_000);
    assert!(media.decoded_video_frames >= 2);
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF; run in native gate"]
fn stop_before_the_first_frame_closes_an_empty_segment() -> Result<(), Error> {
    // A checkpoint reopened just before Stop can close before WGC delivers a
    // frame. Media Foundation reports MF_E_SINK_NO_SAMPLES_PROCESSED; that
    // must reach the checkpoint verifier as an empty segment, not fail Stop.
    crate::windows_runtime::pin_process_mta()?;
    let root = tempfile::tempdir()?;
    let path = root.path().join("empty.mp4");
    let encoder = WgcVideoEncoder::new(640, 480, 30, &path)?;
    assert_eq!(encoder.finish_after_control_stop(Instant::now())?, None);
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF and SHELLX_RECORD_FFMPEG/FFPROBE; run in native gate"]
fn one_frame_just_before_stop_is_a_playable_part() -> Result<(), Error> {
    use std::time::Duration;

    // A checkpoint opened after a rollover can get its first frame only a
    // few tens of milliseconds before Stop. That part must still verify.
    crate::windows_runtime::pin_process_mta()?;
    let ffmpeg = std::env::var("SHELLX_RECORD_FFMPEG")?;
    let ffprobe = std::env::var("SHELLX_RECORD_FFPROBE")?;
    for gap_ms in [10_u64, 40, 88, 200] {
        let root = tempfile::tempdir()?;
        let path = root.path().join("late.mp4");
        let mut encoder = WgcVideoEncoder::new(1920, 1080, 30, &path)?;
        let stop_at = Instant::now();
        encoder.send_snapshot(
            solid_surface(1920, 1080)?,
            5_112_895_216_850,
            stop_at - Duration::from_millis(gap_ms),
        )?;
        encoder.finish_after_control_stop(stop_at)?;
        let media = record_recovery::verify_media(&ffmpeg, &ffprobe, &path)
            .map_err(|error| format!("{gap_ms} ms before Stop: {error}"))?;
        assert!(media.decoded_video_frames >= 1, "{gap_ms} ms: {media:?}");
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF and SHELLX_RECORD_FFMPEG/FFPROBE; run in native gate"]
fn recorded_part_is_hevc_or_h264_and_decodes_at_common_sizes() -> Result<(), Error> {
    use std::time::Duration;

    // SHELLX_RECORD_EXPECT_CODEC names what this PC must pick: "h264" where
    // there is no HEVC encoder, "hevc" where there is one.
    crate::windows_runtime::pin_process_mta()?;
    let ffmpeg = std::env::var("SHELLX_RECORD_FFMPEG")?;
    let ffprobe = std::env::var("SHELLX_RECORD_FFPROBE")?;
    let expected = std::env::var("SHELLX_RECORD_EXPECT_CODEC")?;
    let keep = std::env::var("SHELLX_RECORD_KEEP_DIR").ok();
    let root = tempfile::tempdir()?;
    for (width, height, fps) in [(640, 480, 30), (1920, 1080, 60), (2560, 1440, 30)] {
        let path = root.path().join(format!("{width}x{height}.mp4"));
        let mut encoder = WgcVideoEncoder::new(width, height, fps, &path)?;
        let surface = solid_surface(width, height)?;
        // One second of frames, offered at the rate live capture delivers
        // them: the sample queue is bounded and refuses a burst.
        let period = Duration::from_secs(1) / fps;
        for index in 0..fps {
            let native = 1_000_000 + 10_000_000 * i64::from(index) / i64::from(fps);
            encoder.send_snapshot(surface.clone(), native, Instant::now())?;
            std::thread::sleep(period);
        }
        encoder.finish_after_control_stop(Instant::now())?;
        let media = record_recovery::verify_media(&ffmpeg, &ffprobe, &path)?;
        eprintln!("{width}x{height}@{fps}: {media:?}");
        assert_eq!(media.codec_name.as_deref(), Some(expected.as_str()));
        assert_eq!((media.width, media.height), (Some(width), Some(height)));
        // Sleeps overshoot on a loaded PC, so only the lower bound is tight.
        assert!(
            media.duration_ms >= 900 && media.duration_ms <= 4_000,
            "{media:?}"
        );
        assert!(media.decoded_video_frames >= u64::from(fps), "{media:?}");
        if let Some(keep) = &keep {
            std::fs::copy(&path, Path::new(keep).join(path.file_name().ok_or("name")?))?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF; run in native gate"]
fn a_failed_codec_attempts_source_is_retired_and_the_prepared_one_is_not() -> Result<(), Error> {
    use crate::windows_wgc_encoder_setup::{prepare, PREPARE_LIMIT, SLOW};
    use windows::Storage::Streams::InMemoryRandomAccessStream;

    crate::windows_runtime::pin_process_mta()?;
    // HEVC fails on every PC here: absent, or held past the limit.
    let hold = PREPARE_LIMIT + std::time::Duration::from_secs(1);
    SLOW.set(Some((WriterCodec::Hevc, hold)));
    let (_sender, receiver) = crate::windows_wgc_sample_queue::sample_queue::<Sample>(640, 480)?;
    let receiver = Arc::new(Mutex::new(receiver));
    let failure = Arc::new(Mutex::new(None));
    let stream = InMemoryRandomAccessStream::new()?.cast()?;
    let mut feeds = Vec::new();
    let prepared = prepare(&stream, (640, 480, 30), || {
        let source = super::sample_source::new(640, 480, 30, &receiver, &failure)?;
        feeds.push(source.feed.clone());
        Ok(source)
    });
    SLOW.set(None);
    let prepared = prepared?;
    assert_eq!(prepared.codec, WriterCodec::H264);
    assert_eq!(feeds.len(), 2);
    assert!(feeds[0].is_retired(), "the failed HEVC source");
    assert!(!feeds[1].is_retired(), "the prepared H.264 source");
    drop(prepared);
    assert!(feeds[1].is_retired());
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF and SHELLX_RECORD_FFMPEG/FFPROBE; run in native gate"]
fn a_recorded_part_read_by_its_own_tags_keeps_its_colors() -> Result<(), Error> {
    use std::time::Duration;

    // The writer must read the pixel order the capture delivers, and name the
    // matrix its encoder really used: both differ between hardware and software.
    crate::windows_runtime::pin_process_mta()?;
    let ffmpeg = std::env::var("SHELLX_RECORD_FFMPEG")?;
    let ffprobe = std::env::var("SHELLX_RECORD_FFPROBE")?;
    let root = tempfile::tempdir()?;
    let mut wrong = Vec::new();
    // Either side of the height where the software path changes its matrix.
    for (width, height) in [(640_u32, 480_u32), (1280, 576), (640, 578), (1280, 720)] {
        for color in [[255_u8, 0, 0], [0, 255, 0], [0, 0, 255], [224, 172, 105]] {
            let path = root.path().join("color.mp4");
            let mut encoder = WgcVideoEncoder::new(width, height, 30, &path)?;
            let [r, g, b] = color.map(|value| f32::from(value) / 255.0);
            let surface = colored_surface(width, height, [r, g, b, 1.0])?;
            for index in 0..10_i64 {
                let native = 1_000_000 + 333_333 * index;
                encoder.send_snapshot(surface.clone(), native, Instant::now())?;
                std::thread::sleep(Duration::from_millis(33));
            }
            let codec = encoder.codec;
            encoder.finish_after_control_stop(Instant::now())?;
            let named = std::process::Command::new(&ffprobe)
                .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
                .args(["stream=color_space", "-of", "csv=p=0"])
                .arg(&path)
                .output()?;
            let matrix = match String::from_utf8_lossy(&named.stdout).trim() {
                "bt709" => "bt709",
                "smpte170m" | "bt470bg" => "bt601",
                other => return Err(format!("the part names no SDR matrix: {other:?}").into()),
            };
            let decoded = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&path)
                .args(["-frames:v", "1", "-vf"])
                .arg(format!(
                    "scale=in_color_matrix={matrix}:in_range=tv,format=rgb24,crop=2:2"
                ))
                .args(["-f", "rawvideo", "-"])
                .output()?;
            assert!(decoded.status.success(), "{decoded:?}");
            let got = &decoded.stdout[..3];
            let line =
                format!("{codec:?} {width}x{height} {matrix}: wrote {color:?}, read {got:?}");
            eprintln!("{line}");
            if got.iter().zip(color).any(|(g, w)| g.abs_diff(w) > 8) {
                wrong.push(line);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

// The first picture of a Resume is held in memory. The encoder, and so
// the private output, receives nothing until the owner releases it.
#[test]
#[ignore = "requires Windows D3D/MF; run in native gate"]
fn a_held_first_picture_never_reaches_the_encoder_when_discarded_or_when_stop_wins(
) -> Result<(), Error> {
    crate::windows_runtime::pin_process_mta()?;
    let root = tempfile::tempdir()?;
    let surface = solid_surface(640, 480)?;
    let mut encoder = WgcVideoEncoder::new(640, 480, 30, &root.path().join("held.mp4"))?;
    encoder.set_holding(true);
    assert!(encoder.send_snapshot(surface.clone(), 1_000_000, Instant::now())?);
    assert!(encoder.has_held_picture());
    assert_eq!(
        encoder.offered_samples, 0,
        "nothing offered before the edge"
    );
    assert!(encoder.last_accepted.is_none(), "no stop-time hold either");
    assert!(
        !encoder.send_snapshot(surface, 11_000_000, Instant::now())?,
        "a later picture is not queued behind the append"
    );
    assert_eq!(encoder.offered_samples, 0);
    // Stop wins: the owner discards, and an owned Stop appends no held sample.
    encoder.discard_held();
    assert!(!encoder.has_held_picture());
    assert_eq!(encoder.finish_after_control_stop(Instant::now())?, None);
    Ok(())
}

#[test]
#[ignore = "requires Windows D3D/MF and SHELLX_RECORD_FFMPEG/FFPROBE; run in native gate"]
fn a_released_first_picture_is_kept_in_the_private_output() -> Result<(), Error> {
    use std::time::Duration;

    crate::windows_runtime::pin_process_mta()?;
    let ffmpeg = std::env::var("SHELLX_RECORD_FFMPEG")?;
    let ffprobe = std::env::var("SHELLX_RECORD_FFPROBE")?;
    let root = tempfile::tempdir()?;
    let path = root.path().join("released.mp4");
    let mut encoder = WgcVideoEncoder::new(640, 480, 30, &path)?;
    encoder.set_holding(true);
    let stop_at = Instant::now();
    assert!(encoder.send_snapshot(
        solid_surface(640, 480)?,
        1_000_000,
        stop_at - Duration::from_secs(1),
    )?);
    assert_eq!(encoder.offered_samples, 0);
    encoder.release_held()?;
    assert_eq!(encoder.offered_samples, 1, "the first picture is not lost");
    assert!(!encoder.has_held_picture());
    encoder.finish_after_control_stop(stop_at)?;
    let media = record_recovery::verify_media(&ffmpeg, &ffprobe, &path)?;
    assert!(media.decoded_video_frames >= 1);
    Ok(())
}

// A WGC callback that arrives after Stop won the Resume, while
// the take-back is still stalled. The activation closure has already cleared the
// pending flag, so the callback runs with `holding == false`. Nothing may reach
// the encoder or be held for it.
#[test]
#[ignore = "requires Windows D3D/MF; run in native gate"]
fn a_callback_after_the_stop_verdict_offers_nothing_to_the_encoder() -> Result<(), Error> {
    crate::windows_runtime::pin_process_mta()?;
    let root = tempfile::tempdir()?;
    let mut encoder = WgcVideoEncoder::new(640, 480, 30, &root.path().join("late.mp4"))?;
    encoder.set_holding(true);
    assert!(encoder.send_snapshot(solid_surface(640, 480)?, 1_000_000, Instant::now())?);
    // The verdict under the callback mutex: Stop won.
    encoder.refuse_pictures();
    // The closure also clears the pending flag; the stalled take-back keeps the
    // writer open, and the next callback sets holding from that cleared flag.
    encoder.set_holding(false);
    let offered = encoder.send_snapshot(solid_surface(640, 480)?, 11_000_000, Instant::now())?;
    assert!(!offered, "a late picture was accepted after Stop won");
    assert_eq!(encoder.offered_samples, 0, "nothing reached the encoder");
    assert!(!encoder.has_held_picture());
    assert_eq!(encoder.finish_after_control_stop(Instant::now())?, None);
    Ok(())
}

fn encoder_with_fake_worker_and_stage(
    worker: std::thread::JoinHandle<windows::core::Result<()>>,
    offered_samples: u64,
    stage: Option<record_recovery::SharedPrivateStaging>,
    reaper_observer: Option<std::sync::mpsc::Sender<close::ReaperOutcome>>,
) -> Result<(WgcVideoEncoder, Arc<crate::video_encoder::SourceFeed>), Error> {
    crate::windows_runtime::pin_process_mta()?;
    let (sender, _receiver) = crate::windows_wgc_sample_queue::sample_queue::<Sample>(640, 480)?;
    let descriptor = input_descriptor(640, 480, 30)?;
    let media_source = windows::Media::Core::MediaStreamSource::CreateFromDescriptor(&descriptor)?;
    let feed = Arc::new(crate::video_encoder::SourceFeed::default());
    feed.arm();
    let encoder = WgcVideoEncoder {
        sender: Some(sender),
        worker: Some(close::Worker {
            handle: worker,
            reaper: close::Reaper::start()?,
        }),
        source: Some(crate::windows_wgc_encoder_setup::SampleSource {
            source: media_source,
            handlers: None,
            feed: feed.clone(),
        }),
        scheduling_failure: Arc::new(Mutex::new(None)),
        stage,
        reaper_observer,
        clock: crate::windows_wgc_sample_clock::WgcSampleClock::default(),
        timed_origin: None,
        last_accepted: None,
        terminal_sample_duration: 10_000_000 / 30,
        width: 640,
        height: 480,
        window_fitter: None,
        offered_samples,
        codec: WriterCodec::H264,
        holding: false,
        held: None,
        refused: false,
    };
    Ok((encoder, feed))
}

fn reaper_test_lock() -> std::sync::MutexGuard<'static, ()> {
    super::reaper_registry::test_lock()
}

fn run_wgc_reaper_test_in_child(test_name: &str) -> bool {
    const CHILD: &str = "SHELLX_CUT_WGC_REAPER_TEST_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test_name) {
        return false;
    }
    let output = std::process::Command::new(
        std::env::current_exe().expect("resolve record-capture test executable"),
    )
    .args(["--exact", test_name, "--nocapture"])
    .env(CHILD, test_name)
    .output()
    .expect("start isolated WGC reaper test");
    assert!(
        output.status.success(),
        "isolated {test_name} failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

// Keep the exact tests:: names used to launch isolated reaper cases.
include!("windows_wgc_encoder/worker_tests.rs");
include!("windows_wgc_encoder/recovery_tests.rs");
