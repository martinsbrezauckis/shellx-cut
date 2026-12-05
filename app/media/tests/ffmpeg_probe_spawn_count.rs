//! Count the candidate probe's processes using a deterministic runnable FFmpeg.
#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn candidate_probe_starts_only_the_base_processes() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("ffmpeg");
    let log = dir.path().join("calls");
    let script = format!(
        r#"#!/bin/sh
printf '%s\n' "$*" >> '{}'
case "$*" in
  *-version*) echo 'ffmpeg version 9.0-fixture';;
  *-filters*) printf 'Filters:\n ... subtitles x\n ... vidstabtransform x\n ... zscale x\n ... hwupload x\n ... scale_cuda x\n ... overlay_cuda x\n';;
  *-encoders*) printf 'Encoders:\n V..... h264_nvenc\n V..... libx265\n V..... libvpx-vp9\n V..... libsvtav1\n';;
esac
exit 0
"#,
        log.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    // This test runs in its own process and counts the mocked hardware and CUDA probes.
    std::env::remove_var("SHELLX_CUT_NO_HWENC");
    let caps = cut_media::hwencode::probe_ffmpeg_caps(&bin);
    let calls = std::fs::read_to_string(&log).unwrap();
    println!("SPAWN_COUNT={}\n{}", calls.lines().count(), calls);
    assert!(
        caps.hw.any() && caps.cuda_filters,
        "fixture must exercise hardware and CUDA"
    );
    assert_eq!(
        calls.lines().count(),
        5,
        "version, filters, encoder listing, hardware and CUDA only"
    );
    assert!(
        !calls.contains("yuv420p10le"),
        "ranking must not start 10-bit encodes"
    );
}
cut_core::isolate_test_process!();
