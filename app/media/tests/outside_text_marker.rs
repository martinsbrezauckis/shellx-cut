//! An error that carries words from outside Cut says so with a typed marker,
//! and an error Cut wrote itself does not (the failed-job boundary maps only
//! the marked ones; 0.6.204).

#![cfg(unix)]

use std::path::Path;
use std::process::Command;

use cut_core::ErrorMarker;

const MARKER_STDERR: &str = "FX204B_FFMPEG_STDERR_MARKER";
const CHILD: &str = "CUT_OUTSIDE_TEXT_MARKER_CHILD";

fn fake_ffmpeg(dir: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let tool = dir.join("fake-ffmpeg");
    std::fs::write(
        &tool,
        format!(
            "#!/bin/sh\nprintf '%s\\n' '{MARKER_STDERR} {}' >&2\nexit 3\n",
            tool.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    tool
}

#[test]
fn a_failing_tool_error_is_marked_as_carrying_outside_text() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("clip.mp4");
    std::fs::write(&input, b"not media").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "failing_tool_child", "--nocapture"])
        .env(CHILD, &input)
        .env("SHELLX_CUT_FFMPEG", fake_ffmpeg(dir.path()))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn failing_tool_child() {
    let Some(input) = std::env::var_os(CHILD) else {
        return;
    };
    let args: Vec<String> = vec![
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ];
    let error = cut_media::ffmpeg::run_ffmpeg(&args).unwrap_err();
    assert_eq!(error.code, "ffmpeg", "{error:?}");
    assert!(
        error.cause.contains(MARKER_STDERR),
        "the producer keeps the tool's words for a log: {error:?}"
    );
    assert_eq!(error.marker, Some(ErrorMarker::OutsideCause), "{error:?}");
    assert_eq!(
        error.message, "ffmpeg exited with an error",
        "Cut's phrase has no native status and no tool words: {error:?}"
    );
}

/// Cut's own diagnosis of an empty export carries no marker, so it reaches a
/// failed job unchanged.
#[test]
fn cuts_own_empty_export_error_has_no_marker() {
    let dir = tempfile::tempdir().unwrap();
    let staged = dir.path().join("staged.mp4");
    std::fs::write(&staged, b"").unwrap();
    let error =
        cut_media::publish_staged_file(&staged, &dir.path().join("out.mp4"), false).unwrap_err();
    assert_eq!(error.code, "ffmpeg", "{error:?}");
    assert_eq!(error.message, "The export produced an empty file");
    assert_eq!(error.marker, None, "{error:?}");
}
