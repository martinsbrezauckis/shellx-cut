//! A media inspector that fails on a file must not put its own words or the
//! file's path into the error Cut returns (error-text rule, 0.6.204).

#![cfg(unix)]

use std::path::Path;
use std::process::Command;

const MARKER_STDERR: &str = "FX204_PROBE_STDERR_MARKER";
const MARKER_PATH: &str = "fx204-probe-input-dir";
const CHILD: &str = "CUT_FFPROBE_FAILURE_TEXT_CHILD";

fn fake_probe(dir: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let tool = dir.join("fake-ffprobe");
    // Fails like ffprobe does on a damaged file, and writes a marker plus its
    // own path into stderr so a leak of either is visible.
    std::fs::write(
        &tool,
        format!(
            "#!/bin/sh\nprintf '%s\\n' '[mov,mp4 @ 0x55d] moov atom not found' '{MARKER_STDERR} {}' >&2\nexit 19\n",
            tool.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    tool
}

fn run_child(test: &str) {
    let dir = tempfile::tempdir().unwrap();
    let input_dir = dir.path().join(MARKER_PATH);
    std::fs::create_dir_all(&input_dir).unwrap();
    std::fs::write(input_dir.join("clip.mp4"), b"not media").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, &input_dir)
        .env("SHELLX_CUT_FFPROBE", fake_probe(dir.path()))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_no_leak(label: &str, error: &cut_core::CutError) {
    let text = serde_json::to_string(error).unwrap();
    for needle in [
        MARKER_STDERR,
        MARKER_PATH,
        "clip.mp4",
        "moov atom",
        "0x55d",
        "/",
    ] {
        assert!(
            !text.contains(needle),
            "{label}: `{needle}` leaked into the error: {text}"
        );
    }
}

#[test]
fn failed_ffprobe_error_carries_no_path_or_tool_text() {
    run_child("failed_ffprobe_error_child");
}

#[test]
fn failed_ffprobe_error_child() {
    let Some(dir) = std::env::var_os(CHILD) else {
        return;
    };
    let error = cut_media::ffmpeg::ffprobe_json(&Path::new(&dir).join("clip.mp4")).unwrap_err();
    assert_eq!(error.code, "ffmpeg");
    assert!(!error.cause.is_empty());
    assert!(error.suggested_action.is_some());
    assert_no_leak("ffprobe_json", &error);
    assert_eq!(error.marker, Some(cut_core::ErrorMarker::ProbeRejected));
}

/// Import and relink still tell "ffprobe read the file and rejected it" from
/// "ffprobe could not run", now by the typed marker.
#[test]
fn probe_source_still_calls_a_rejected_file_unreadable_media() {
    run_child("probe_source_rejected_child");
}

#[test]
fn probe_source_rejected_child() {
    let Some(dir) = std::env::var_os(CHILD) else {
        return;
    };
    let error = cut_media::probe_source(&Path::new(&dir).join("clip.mp4")).unwrap_err();
    assert_eq!(error.code, "unreadable_media", "{error:?}");
    assert!(
        error.message.starts_with("clip.mp4 cannot be used"),
        "{error:?}"
    );
    assert!(
        error.cause.ends_with(
            "The media inspector found no readable video, audio or picture data in the file."
        ),
        "{error:?}"
    );
    let text = serde_json::to_string(&error).unwrap();
    for needle in [MARKER_STDERR, "moov atom", "0x55d"] {
        assert!(!text.contains(needle), "`{needle}` leaked: {text}");
    }
    assert!(
        matches!(
            error.marker,
            Some(cut_core::ErrorMarker::FilePathInCause(_))
        ),
        "{error:?}"
    );
}
