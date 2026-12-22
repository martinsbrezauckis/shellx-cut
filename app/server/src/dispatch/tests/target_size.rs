use super::*;

#[test]
fn target_size_bitrate_rejects_values_that_would_wrap() {
    let kbps = target_size_video_kbps(25.0, 10_000, 192).expect("normal target size bitrate");
    assert_eq!(kbps, 18_259);

    let err = target_size_video_kbps(f64::from(u32::MAX), 100, 0)
        .expect_err("computed video bitrate must not wrap u32");
    assert_eq!(err.code, error_codes::INVALID_ARGS);
    assert!(
        err.cause.contains("exceeds u32::MAX"),
        "cause explains overflow guard: {}",
        err.cause
    );
}

#[test]
fn target_size_budget_uses_selected_audio_rate() {
    let duration_ms = 600_000;
    let target_mb = 25.0;
    for (format, quality, expected_audio_kbps) in [
        ("h264", "standard", 192),
        ("h264", "high", 256),
        ("hevc", "high", 192),
        ("vp9", "high", 160),
    ] {
        let (_, audio_args, _) = cut_media::render::format_codec_args(format, quality).unwrap();
        let audio_kbps = cut_media::render::encoded_audio_bitrate_kbps(&audio_args).unwrap();
        assert_eq!(audio_kbps, expected_audio_kbps, "{format}/{quality}");
        let video_kbps = target_size_video_kbps(target_mb, duration_ms, audio_kbps).unwrap();
        let projected_mb = f64::from(video_kbps + audio_kbps) * 600.0 / (8.0 * 1024.0);
        assert!(
            projected_mb < target_mb,
            "{format}/{quality}: {projected_mb} MB"
        );
    }

    let (_, audio_args, _) = cut_media::render::format_codec_args("h264", "high").unwrap();
    let overridden = cut_media::render::set_audio_bitrate(audio_args, 384);
    assert_eq!(
        cut_media::render::encoded_audio_bitrate_kbps(&overridden),
        Some(384)
    );
    let err = target_size_video_kbps(20.0, duration_ms, 384).unwrap_err();
    assert_eq!(err.code, error_codes::INVALID_ARGS);
}
