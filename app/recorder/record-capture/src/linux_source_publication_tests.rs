use std::fs;
use std::path::{Path, PathBuf};

use tempfile::tempdir;

use super::{normalized_filter, resolve_quality};

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

fn fake_tools(root: &Path, final_path: &Path) -> (String, String, PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let ffmpeg = root.join("fake-ffmpeg");
    let ffprobe = root.join("fake-ffprobe");
    let args = root.join("ffmpeg-args.txt");
    let probe_calls = root.join("ffprobe-calls.txt");
    fs::write(
        &ffmpeg,
        format!(
            "#!/bin/sh\nlast=\nfor arg in \"$@\"; do last=\"$arg\"; done\n[ \"$last\" != {} ] || exit 90\n[ \"$last\" != '-' ] || {{ printf 'frame=1\\nprogress=end\\n'; exit 0; }}\nprintf '%s\\n' \"$@\" > {}\nprintf stage > \"$last\"\n",
            shell_quote(final_path),
            shell_quote(&args),
        ),
    )
    .unwrap();
    fs::write(
        &ffprobe,
        format!(
            "#!/bin/sh\nprintf 'probe\\n' >> {}\nprintf '{{\"format\":{{\"duration\":\"0.100\"}},\"streams\":[{{\"codec_type\":\"video\",\"codec_name\":\"h264\",\"width\":1280,\"height\":720,\"nb_read_frames\":\"1\",\"avg_frame_rate\":\"30000/1001\",\"r_frame_rate\":\"30/1\"}}]}}'\n",
            shell_quote(&probe_calls),
        ),
    )
    .unwrap();
    for tool in [&ffmpeg, &ffprobe] {
        fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).unwrap();
    }
    (
        ffmpeg.display().to_string(),
        ffprobe.display().to_string(),
        args,
        probe_calls,
    )
}

fn assert_private_ffmpeg_target(args: &Path, final_path: &Path) {
    let args = fs::read_to_string(args).unwrap();
    assert!(args.lines().any(|arg| arg == "-n"));
    assert!(
        !args
            .lines()
            .any(|arg| arg == final_path.display().to_string()),
        "ffmpeg must never receive final source.mp4 as its output target"
    );
}

#[test]
fn final_source_publication_uses_one_verifier_without_a_cadence_reprobe() {
    let root = tempdir().unwrap();
    let raw = root.path().join("raw.mp4");
    let final_path = root.path().join("source.mp4");
    fs::write(&raw, b"raw").unwrap();
    let (ffmpeg, ffprobe, args, probe_calls) = fake_tools(root.path(), &final_path);

    let verified =
        super::normalize_and_publish(&raw, &final_path, 100, 30, &ffmpeg, &ffprobe, None).unwrap();
    assert_eq!(fs::read(&final_path).unwrap(), b"stage");
    assert_private_ffmpeg_target(&args, &final_path);
    assert_eq!(
        verified.media.avg_frame_rate,
        record_core::FrameRate::from_ffprobe("30000/1001")
    );
    assert_eq!(
        verified.media.r_frame_rate,
        record_core::FrameRate::from_ffprobe("30/1")
    );
    assert_eq!(
        fs::read_to_string(probe_calls).unwrap().lines().count(),
        1,
        "final source publication uses its mandatory verifier once, never a cadence re-probe"
    );
    assert!(
        !fs::read_dir(root.path())
            .unwrap()
            .flatten()
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .contains("source-normalize")),
        "a successfully published stage leaves no private directory behind"
    );
    assert!(!Path::new(env!("CARGO_MANIFEST_DIR")).join("-").exists());
}

#[test]
fn stalled_normalization_keeps_raw_media_and_receipts() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    let root = tempdir().unwrap();
    let raw = root.path().join("raw.mp4");
    let final_path = root.path().join("source.mp4");
    fs::write(&raw, b"raw").unwrap();
    let _owner = record_recovery::ManifestOwner::begin(
        root.path(),
        record_recovery::CaptureStart::new("stalled-normalization", 15_000),
    )
    .unwrap();
    let journal = root.path().join(record_recovery::MANIFEST_FILE);
    let receipt = fs::read(&journal).unwrap();
    let (ffmpeg, ffprobe, _, probe_calls) = fake_tools(root.path(), &final_path);
    let stalling_tool = root.path().join("stalling-tool");
    let pid_path = root.path().join("child-pid");
    let finished = root.path().join("child-finished");
    fs::write(&stalling_tool, format!(
        "#!/bin/sh\nfor arg in \"$@\"; do last=\"$arg\"; done\nprintf '%s' \"$$\" > {}\nprintf partial > \"$last\"\nsleep 15\nprintf done > {}\nexec {} \"$@\"\n",
        shell_quote(&pid_path), shell_quote(&finished), shell_quote(Path::new(&ffmpeg)),
    )).unwrap();
    fs::set_permissions(&stalling_tool, fs::Permissions::from_mode(0o755)).unwrap();

    let result = super::normalize_with_budget(
        &raw,
        &final_path,
        100,
        30,
        (stalling_tool.to_str().unwrap(), &ffprobe),
        None,
        // Give the child time to start even when the test runner is busy.
        Duration::from_secs(5),
    );
    assert!(
        result.is_err(),
        "normalization published after its deadline"
    );
    let pid = fs::read_to_string(pid_path).unwrap().parse().unwrap();
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "normalization child still exists"
    );
    assert!(!final_path.exists());
    assert!(!finished.exists(), "normalization ran past its deadline");
    assert!(!probe_calls.exists());
    assert_eq!(fs::read(&raw).unwrap(), b"raw");
    assert_eq!(fs::read(journal).unwrap(), receipt);
    assert_eq!(
        fs::read_dir(root.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry
                .file_name()
                .to_string_lossy()
                .contains("source-normalize"))
            .count(),
        0
    );
}

#[test]
fn normalization_preserves_existing_or_linked_final_without_giving_ffmpeg_that_path() {
    use std::os::unix::fs::symlink;

    for linked in [false, true] {
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let raw = root.path().join("raw.mp4");
        let final_path = root.path().join("source.mp4");
        fs::write(&raw, b"raw").unwrap();
        let preserved = if linked {
            let target = outside.path().join("outside.mp4");
            fs::write(&target, b"linked final remains untouched").unwrap();
            symlink(&target, &final_path).unwrap();
            target
        } else {
            fs::write(&final_path, b"existing final remains untouched").unwrap();
            final_path.clone()
        };
        let (ffmpeg, ffprobe, args, _probe_calls) = fake_tools(root.path(), &final_path);

        assert!(
            super::normalize_and_publish(&raw, &final_path, 100, 30, &ffmpeg, &ffprobe, None)
                .is_err()
        );
        assert_private_ffmpeg_target(&args, &final_path);
        assert!(fs::read(&preserved)
            .unwrap()
            .ends_with(b"final remains untouched"));
        assert!(!Path::new(env!("CARGO_MANIFEST_DIR")).join("-").exists());
    }
}

#[test]
fn quality_filter_downscales_without_upscaling_and_keeps_codec_controls_private() {
    let request = record_core::CaptureQualityRequest::new(
        record_core::CaptureOutputSize::P1080,
        record_core::CaptureQualityProfile::Standard,
    );
    let filter = normalized_filter(30, Some(&request));
    assert!(filter.starts_with("scale=-2:min(1080\\,ih),fps=30"));
    assert!(!filter.contains("crf"));
    assert_eq!(super::profile_crf(Some(&request)), "23");
}

#[test]
fn normalization_threads_requested_quality_into_the_verified_resolution() {
    let root = tempdir().unwrap();
    let raw = root.path().join("raw.mp4");
    let final_path = root.path().join("source.mp4");
    fs::write(&raw, b"raw").unwrap();
    let (ffmpeg, ffprobe, args, _probe_calls) = fake_tools(root.path(), &final_path);
    let request = record_core::CaptureQualityRequest::new(
        record_core::CaptureOutputSize::P720,
        record_core::CaptureQualityProfile::Standard,
    );

    let normalized = super::normalize_and_publish(
        &raw,
        &final_path,
        100,
        30,
        &ffmpeg,
        &ffprobe,
        Some(&request),
    )
    .unwrap();
    let invocation = fs::read_to_string(args).unwrap();
    assert!(invocation.contains("scale=-2:min(720\\,ih),fps=30"));
    assert!(invocation
        .lines()
        .collect::<Vec<_>>()
        .windows(2)
        .any(|pair| { pair == ["-crf", "23"] }));
    let quality = normalized.quality.unwrap();
    assert_eq!(quality.requested, request);
    assert_eq!((quality.width, quality.height), (1_280, 720));
}

#[test]
fn quality_resolution_requires_final_dimensions_and_the_expected_verified_codec() {
    let request = record_core::CaptureQualityRequest::new(
        record_core::CaptureOutputSize::P720,
        record_core::CaptureQualityProfile::High,
    );
    let media = record_recovery::MediaFacts {
        duration_ms: 100,
        decoded_video_frames: 3,
        has_audio: false,
        width: Some(1_280),
        height: Some(720),
        codec_name: Some("h264".into()),
        avg_frame_rate: None,
        r_frame_rate: None,
        color: None,
    };
    let resolution = resolve_quality(request.clone(), &media).unwrap();
    assert_eq!((resolution.width, resolution.height), (1_280, 720));
    assert_eq!(resolution.encoder, "libx264");
    let mut incompatible = media;
    incompatible.codec_name = Some("hevc".into());
    assert!(resolve_quality(request, &incompatible).is_err());
}

#[test]
fn paused_raw_without_producer_origin_is_refused_before_normalization() {
    let dir = tempdir().unwrap();
    let raw = dir.path().join("raw.mp4");
    let output = dir.path().join("source.mp4");
    fs::write(&raw, b"unattested raw capture").unwrap();
    let mut owner = record_recovery::ManifestOwner::begin(
        dir.path(),
        record_recovery::CaptureStart::new("raw-origin", 15_000),
    )
    .unwrap();
    let part = owner.begin_segment(0, 0).unwrap();
    fs::write(&part, b"checkpoint").unwrap();
    owner
        .publish(
            0,
            &part,
            record_recovery::CheckpointFacts {
                start_ms: 0,
                end_ms: 100,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            record_recovery::MediaFacts {
                duration_ms: 100,
                decoded_video_frames: 3,
                has_audio: false,
                width: Some(64),
                height: Some(36),
                codec_name: Some("h264".into()),
                avg_frame_rate: None,
                r_frame_rate: None,
                color: None,
            },
        )
        .unwrap();
    owner.pause_start(100).unwrap();
    let (ffmpeg, ffprobe, args, _) = fake_tools(dir.path(), &output);
    let before = fs::read(dir.path().join(record_recovery::MANIFEST_FILE)).unwrap();
    let result = super::normalize_and_publish(&raw, &output, 100, 30, &ffmpeg, &ffprobe, None);
    assert!(
        result.is_err(),
        "normalization cannot mint origin for an untrusted paused raw source"
    );
    assert!(
        !args.exists(),
        "untrusted input must be refused before FFmpeg"
    );
    assert!(!output.exists());
    assert_eq!(fs::read(&raw).unwrap(), b"unattested raw capture");
    assert_eq!(
        fs::read(dir.path().join(record_recovery::MANIFEST_FILE)).unwrap(),
        before
    );
}

#[test]
fn fresh_paused_normalization_keeps_producer_origin() {
    let dir = tempdir().unwrap();
    let raw = dir.path().join("raw.mp4");
    let output = dir.path().join("source.mp4");
    let mut owner = record_recovery::ManifestOwner::begin(
        dir.path(),
        record_recovery::CaptureStart::new("normalized-origin", 15_000),
    )
    .unwrap();
    let part = owner.begin_segment(0, 0).unwrap();
    assert!(std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=64x36:r=30",
            "-frames:v",
            "3",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p"
        ])
        .arg(&part)
        .status()
        .unwrap()
        .success());
    let media = record_recovery::verify_media("ffmpeg", "ffprobe", &part).unwrap();
    owner
        .publish(
            0,
            &part,
            record_recovery::CheckpointFacts {
                start_ms: 0,
                end_ms: 100,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            media,
        )
        .unwrap();
    owner.pause_start(100).unwrap();
    let segments = record_recovery::read_manifest(dir.path())
        .unwrap()
        .checkpoints;
    record_recovery::stitch_complete_with_media(
        dir.path(),
        &segments,
        "ffmpeg",
        "ffprobe",
        "raw.mp4",
    )
    .unwrap();
    let (ffmpeg, ffprobe, _, _) = fake_tools(dir.path(), &output);
    super::normalize_and_publish(&raw, &output, 100, 30, &ffmpeg, &ffprobe, None).unwrap();
    assert!(
        cut_media::cache_trust::trusted(&output),
        "fresh normalized source must carry producer origin"
    );
    fs::remove_file(&output).unwrap();
    let journal = dir.path().join(record_recovery::MANIFEST_FILE);
    let original = fs::read_to_string(&journal).unwrap();
    fs::remove_file(&journal).unwrap();
    let missing_facts =
        super::normalize_and_publish(&raw, &output, 100, 30, &ffmpeg, &ffprobe, None);
    assert!(
        missing_facts.is_err(),
        "missing paused capture facts cannot downgrade normalization to legacy"
    );
    assert!(!output.exists());
    let no_pause = original
        .lines()
        .filter(|line| {
            let entry: serde_json::Value = serde_json::from_str(line).unwrap();
            !matches!(entry["kind"].as_str(), Some("pause_start" | "pause_end"))
        })
        .map(|line| {
            line.to_string()
                + "
"
        })
        .collect::<String>();
    fs::write(journal, no_pause).unwrap();
    let changed_facts =
        super::normalize_and_publish(&raw, &output, 100, 30, &ffmpeg, &ffprobe, None);
    assert!(
        changed_facts.is_err(),
        "replaced pause facts cannot downgrade normalization to legacy"
    );
    assert!(!output.exists());
}
