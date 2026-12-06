use cut_core::{error_codes, CutError, Edl, Project, ProjectSettings};
use std::fs;
use std::path::Path;
use std::process::Command;

#[cfg(unix)]
#[test]
fn failed_ffprobe_and_spawn_failures_keep_path_and_stderr_out_of_error() {
    use std::os::unix::fs::PermissionsExt;

    const CHILD: &str = "CUT_SOUND_LEVEL_EXTRA_TEST_MODE";
    const MARKER_STDERR: &str = "FX204_SOUND_PROBE_STDERR_MARKER";
    const MARKER_PATH: &str = "fx204-sound-marker-path";

    if let Ok(mode) = std::env::var(CHILD) {
        let input = std::env::var_os("CUT_SOUND_LEVEL_EXTRA_INPUT").unwrap();
        let project = Project::new("Sound extra", ProjectSettings::default());
        let error: CutError =
            super::super::measure_sound_in_export(Path::new(&input), &project, &Edl::default())
                .unwrap_err();
        let serialized = serde_json::to_string(&error).unwrap();
        match mode.as_str() {
            "ffprobe_exit" | "ffprobe_bad_json" | "ffprobe_spawn" | "ffmpeg_spawn" => {
                assert_eq!(error.code, error_codes::FFMPEG, "{serialized}");
                assert_eq!(
                    error.message, "The exported sound could not be measured",
                    "{serialized}"
                );
            }
            "ffprobe_missing" | "ffmpeg_missing" => {
                assert_eq!(error.code, error_codes::TOOL_MISSING, "{serialized}");
            }
            other => panic!("unexpected mode {other}"),
        }
        assert!(
            !serialized.contains(MARKER_STDERR)
                && !serialized.contains(MARKER_PATH)
                && !serialized.contains("os error")
                && !serialized.contains("Permission denied")
                && !serialized.contains("No such file"),
            "leaked raw detail in {mode}: {serialized}"
        );
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let marker_dir = dir.path().join(MARKER_PATH);
    fs::create_dir_all(&marker_dir).unwrap();
    let input = marker_dir.join("marker-export.mp4");
    fs::write(&input, b"stand-in export").unwrap();

    let ffprobe_fail = marker_dir.join("ffprobe-fail");
    fs::write(
        &ffprobe_fail,
        format!(
            "#!/bin/sh\nprintf '%s\\n' '{MARKER_STDERR} {}' >&2\nexit 17\n",
            input.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&ffprobe_fail, fs::Permissions::from_mode(0o700)).unwrap();

    let ffprobe_bad_json = marker_dir.join("ffprobe-bad-json");
    fs::write(
        &ffprobe_bad_json,
        format!(
            "#!/bin/sh\nprintf '%s\\n' '{MARKER_STDERR} {}'\n",
            input.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&ffprobe_bad_json, fs::Permissions::from_mode(0o700)).unwrap();

    let ffprobe_ok = marker_dir.join("ffprobe-ok");
    fs::write(
        &ffprobe_ok,
        "#!/bin/sh\nprintf '%s\\n' '{\"streams\":[{\"codec_type\":\"audio\",\"duration\":\"1.0\"}],\"format\":{\"duration\":\"1.0\"}}'\n",
    )
    .unwrap();
    fs::set_permissions(&ffprobe_ok, fs::Permissions::from_mode(0o700)).unwrap();

    let ffprobe_unexec = marker_dir.join("ffprobe-unexec");
    fs::write(&ffprobe_unexec, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&ffprobe_unexec, fs::Permissions::from_mode(0o600)).unwrap();

    let ffmpeg_unexec = marker_dir.join("ffmpeg-unexec");
    fs::write(&ffmpeg_unexec, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&ffmpeg_unexec, fs::Permissions::from_mode(0o600)).unwrap();

    let missing_ffprobe = marker_dir.join("missing-ffprobe");
    let missing_ffmpeg = marker_dir.join("missing-ffmpeg");

    let cases = [
        ("ffprobe_exit", &ffprobe_fail, &ffmpeg_unexec),
        ("ffprobe_bad_json", &ffprobe_bad_json, &ffmpeg_unexec),
        ("ffprobe_spawn", &ffprobe_unexec, &ffmpeg_unexec),
        ("ffprobe_missing", &missing_ffprobe, &ffmpeg_unexec),
        ("ffmpeg_spawn", &ffprobe_ok, &ffmpeg_unexec),
        ("ffmpeg_missing", &ffprobe_ok, &missing_ffmpeg),
    ];

    for (mode, probe_bin, ffmpeg_bin) in cases {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sound_export::sound_level::extra_tests::failed_ffprobe_and_spawn_failures_keep_path_and_stderr_out_of_error",
                "--nocapture",
            ])
            .env(CHILD, mode)
            .env("CUT_SOUND_LEVEL_EXTRA_INPUT", &input)
            .env("SHELLX_CUT_FFPROBE", probe_bin)
            .env("SHELLX_CUT_FFMPEG", ffmpeg_bin)
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "mode={mode} failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_sound_measurement_failures_keep_path_and_os_detail_out_of_error() {
    const CHILD: &str = "CUT_SOUND_LEVEL_WIN_TEST_MODE";
    const MARKER_PATH: &str = "fx204-sound-marker-win";

    if let Ok(mode) = std::env::var(CHILD) {
        let input = std::env::var_os("CUT_SOUND_LEVEL_WIN_INPUT").unwrap();
        let project = Project::new("Sound win", ProjectSettings::default());
        let error: CutError =
            super::super::measure_sound_in_export(Path::new(&input), &project, &Edl::default())
                .unwrap_err();
        let serialized = serde_json::to_string(&error).unwrap();
        match mode.as_str() {
            "ffprobe_missing" => assert_eq!(error.code, error_codes::TOOL_MISSING, "{serialized}"),
            "ffprobe_spawn" => {
                assert_eq!(error.code, error_codes::FFMPEG, "{serialized}");
                assert_eq!(
                    error.message, "The exported sound could not be measured",
                    "{serialized}"
                );
            }
            other => panic!("unexpected mode {other}"),
        }
        assert!(
            !serialized.contains(MARKER_PATH) && !serialized.contains("os error"),
            "leaked raw detail in {mode}: {serialized}"
        );
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let marker_dir = dir.path().join(MARKER_PATH);
    fs::create_dir_all(&marker_dir).unwrap();
    let input = marker_dir.join("marker-export.mp4");
    fs::write(&input, b"stand-in export").unwrap();

    let bad_ffprobe = marker_dir.join("ffprobe.exe");
    fs::write(&bad_ffprobe, b"not a valid win32 executable").unwrap();
    let missing_ffprobe = marker_dir.join("missing-ffprobe.exe");

    for (mode, probe_bin) in [
        ("ffprobe_missing", &missing_ffprobe),
        ("ffprobe_spawn", &bad_ffprobe),
    ] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sound_export::sound_level::extra_tests::windows_sound_measurement_failures_keep_path_and_os_detail_out_of_error",
                "--nocapture",
            ])
            .env(CHILD, mode)
            .env("CUT_SOUND_LEVEL_WIN_INPUT", &input)
            .env("SHELLX_CUT_FFPROBE", probe_bin)
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "mode={mode} failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(unix)]
fn capture_tracing_fields<F, R>(run: F) -> (R, Vec<Vec<String>>)
where
    F: FnOnce() -> R,
{
    use std::sync::{Arc, Mutex};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<Vec<String>>>>);

    struct FieldCollector(Vec<String>);
    impl Visit for FieldCollector {
        fn record_debug(&mut self, field: &Field, _value: &dyn std::fmt::Debug) {
            self.0.push(field.name().to_string());
        }
    }

    impl Subscriber for Capture {
        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _span: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _span: &Id, _values: &Record<'_>) {}
        fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut collector = FieldCollector(Vec::new());
            event.record(&mut collector);
            self.0.lock().unwrap().push(collector.0);
        }
        fn enter(&self, _span: &Id) {}
        fn exit(&self, _span: &Id) {}
    }

    let capture = Capture::default();
    let result = tracing::subscriber::with_default(capture.clone(), run);
    let events = capture.0.lock().unwrap().clone();
    (result, events)
}

#[cfg(not(unix))]
fn capture_tracing_fields<F, R>(run: F) -> (R, Vec<Vec<String>>)
where
    F: FnOnce() -> R,
{
    use std::sync::{Arc, Mutex};
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<Vec<String>>>>);

    struct FieldCollector(Vec<String>);
    impl Visit for FieldCollector {
        fn record_debug(&mut self, field: &Field, _value: &dyn std::fmt::Debug) {
            self.0.push(field.name().to_string());
        }
    }

    impl Subscriber for Capture {
        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _span: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _span: &Id, _values: &Record<'_>) {}
        fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut collector = FieldCollector(Vec::new());
            event.record(&mut collector);
            self.0.lock().unwrap().push(collector.0);
        }
        fn enter(&self, _span: &Id) {}
        fn exit(&self, _span: &Id) {}
    }

    let capture = Capture::default();
    let result = tracing::subscriber::with_default(capture.clone(), run);
    let events = capture.0.lock().unwrap().clone();
    (result, events)
}

fn assert_single_diagnostic_render_log(events: &[Vec<String>]) {
    let matching: Vec<&Vec<String>> = events
        .iter()
        .filter(|fields| fields.iter().any(|f| f == "render_id"))
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "expected 1 render_id log event: {events:?}"
    );
    let fields = matching[0];
    assert!(
        !fields.iter().any(|f| f == "exit_code"),
        "log must not include exit_code: {fields:?}"
    );
    let non_id: Vec<&String> = fields
        .iter()
        .filter(|f| *f != "render_id" && *f != "message")
        .collect();
    assert_eq!(
        non_id.len(),
        1,
        "log must include only render_id and one kind/code field: {fields:?}"
    );
    assert!(
        non_id[0] == "kind" || non_id[0] == "code",
        "unexpected field besides render_id: {fields:?}"
    );
}

#[test]
fn mapped_measurement_failures_log_only_render_id_and_one_kind_or_code_field() {
    for kind in ["ffprobe", "ffmpeg_input", "ffmpeg_run"] {
        let (err, events) = capture_tracing_fields(|| {
            super::map_measurement_error(
                CutError::new(error_codes::FFMPEG, "raw message", "raw cause"),
                kind,
                Some("render-log-map-1"),
            )
        });
        assert_eq!(err.code, error_codes::FFMPEG);
        assert_single_diagnostic_render_log(&events);
    }
}

#[cfg(unix)]
#[test]
fn ffmpeg_exit_failure_logs_only_render_id_and_one_kind_or_code_field() {
    use std::os::unix::fs::PermissionsExt;

    const CHILD: &str = "CUT_SOUND_LEVEL_LOG_TEST_CHILD";
    if let Ok(input) = std::env::var(CHILD) {
        let project = Project::new("Sound log", ProjectSettings::default());
        let control = cut_media::ffmpeg::OwnedProcessControl::bounded(
            std::time::Duration::from_secs(30),
            || false,
        );
        let (res, events) = capture_tracing_fields(|| {
            super::measure(
                Path::new(&input),
                &project,
                &Edl::default(),
                &control,
                Some("render-log-test-1"),
            )
        });
        let err = res.unwrap_err();
        assert_eq!(err.code, error_codes::FFMPEG);
        assert_single_diagnostic_render_log(&events);
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("export.mp4");
    fs::write(&input, b"stand-in export").unwrap();
    let ffprobe_ok = dir.path().join("ffprobe-ok");
    fs::write(
        &ffprobe_ok,
        "#!/bin/sh\nprintf '%s\\n' '{\"streams\":[{\"codec_type\":\"audio\",\"duration\":\"1.0\"}],\"format\":{\"duration\":\"1.0\"}}'\n",
    )
    .unwrap();
    fs::set_permissions(&ffprobe_ok, fs::Permissions::from_mode(0o700)).unwrap();

    let ffmpeg_fail = dir.path().join("ffmpeg-fail");
    fs::write(&ffmpeg_fail, "#!/bin/sh\nexit 17\n").unwrap();
    fs::set_permissions(&ffmpeg_fail, fs::Permissions::from_mode(0o700)).unwrap();

    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "sound_export::sound_level::extra_tests::ffmpeg_exit_failure_logs_only_render_id_and_one_kind_or_code_field",
            "--nocapture",
        ])
        .env(CHILD, &input)
        .env("SHELLX_CUT_FFPROBE", &ffprobe_ok)
        .env("SHELLX_CUT_FFMPEG", &ffmpeg_fail)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "child failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn ffprobe_failure_logs_only_render_id_and_one_kind_or_code_field() {
    use std::os::unix::fs::PermissionsExt;

    const CHILD: &str = "CUT_SOUND_LEVEL_PROBE_LOG_TEST_CHILD";
    if let Ok(input) = std::env::var(CHILD) {
        let project = Project::new("Sound probe log", ProjectSettings::default());
        let control = cut_media::ffmpeg::OwnedProcessControl::bounded(
            std::time::Duration::from_secs(30),
            || false,
        );
        let (res, events) = capture_tracing_fields(|| {
            super::measure(
                Path::new(&input),
                &project,
                &Edl::default(),
                &control,
                Some("render-log-probe-1"),
            )
        });
        let err = res.unwrap_err();
        assert_eq!(err.code, error_codes::FFMPEG);
        assert_single_diagnostic_render_log(&events);
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("export.mp4");
    fs::write(&input, b"stand-in export").unwrap();
    let ffprobe_fail = dir.path().join("ffprobe-fail");
    fs::write(
        &ffprobe_fail,
        "#!/bin/sh\necho 'STDERR_MARKER' >&2\nexit 19\n",
    )
    .unwrap();
    fs::set_permissions(&ffprobe_fail, fs::Permissions::from_mode(0o700)).unwrap();

    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "sound_export::sound_level::extra_tests::ffprobe_failure_logs_only_render_id_and_one_kind_or_code_field",
            "--nocapture",
        ])
        .env(CHILD, &input)
        .env("SHELLX_CUT_FFPROBE", &ffprobe_fail)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "child failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
