//! Failed-job text by route (0.6.204). Each background job below ends in an
//! error whose source carries outside words: a helper program's stderr, a
//! helper's path, or an operating-system error. `jobs.status` and `jobs.list`
//! must show the failed job with fixed Cut text and none of those words.

use super::captions_refusal::SidecarEnv;
use super::private_home::run_with_private_home;
use super::render_check_outcome::{make_clip, project_with};
use super::{lock_agent_cli_env, test_actor, wait_job};
use crate::dispatch::dispatch;
use crate::jobs::JobState;
use crate::state::AppState;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const STDERR_MARKER: &str = "FX204B_HELPER_STDERR_MARKER";
const PATH_MARKER: &str = "fx204b-helper-secret-dir";

/// A folder named by the path marker that holds a Python stand-in which fails
/// like a crashed helper, writing the marker and its own arguments (the script
/// path) to stderr. The script files exist so the captions tools count as
/// installed and the job really starts.
struct FakeHelper {
    _root: tempfile::TempDir,
    dir: PathBuf,
    python: PathBuf,
}

impl FakeHelper {
    fn new() -> Self {
        Self::failing_with(1)
    }

    /// A helper that exits with `status` after writing the markers to stderr.
    fn failing_with(status: i32) -> Self {
        Self::with_body(&format!(
            "printf '%s\\n' '{STDERR_MARKER}' \"$0 $*\" >&2\nexit {status}\n"
        ))
    }

    /// A helper that exits 0 and prints text that is not a result, with the
    /// markers inside it.
    fn answering_with_garbage() -> Self {
        Self::with_body(&format!(
            "printf '%s\\n' '{STDERR_MARKER} not json'\nexit 0\n"
        ))
    }

    fn with_body(body: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(PATH_MARKER);
        std::fs::create_dir_all(&dir).unwrap();
        for script in ["instruments.py", "diarize_runner.py"] {
            std::fs::write(dir.join(script), "").unwrap();
        }
        let python = dir.join("python");
        std::fs::write(&python, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            _root: root,
            dir,
            python,
        }
    }

    fn env(&self) -> SidecarEnv {
        SidecarEnv::with_python(&self.dir, &self.python)
    }
}

/// Set up `project_with` with no inherited captions runtime so the background
/// `enrich` job finishes cleanly before the test changes process-wide env vars.
async fn project_without_sidecar(name: &str, keep_percent: usize) -> (tempfile::TempDir, AppState) {
    let no_sidecar_dir = tempfile::tempdir().unwrap();
    let _no_sidecar = SidecarEnv::without_python(no_sidecar_dir.path());
    project_with(name, keep_percent).await
}

// Run both overrides in private child processes. The CLI lock only coordinates
// its holders. Concurrent renders check SHELLX_CUT_FFPROBE on every dispatch
// and would see the missing file or a shim that may be deleted before launch.
struct FfprobeEnv(Option<std::ffi::OsString>);

impl FfprobeEnv {
    fn set(path: &std::path::Path) -> Self {
        let previous = std::env::var_os("SHELLX_CUT_FFPROBE");
        std::env::set_var("SHELLX_CUT_FFPROBE", path);
        cut_media::toolpath::refresh_media_tools();
        Self(previous)
    }
}

impl Drop for FfprobeEnv {
    fn drop(&mut self) {
        match self.0.take() {
            Some(value) => std::env::set_var("SHELLX_CUT_FFPROBE", value),
            None => std::env::remove_var("SHELLX_CUT_FFPROBE"),
        }
        cut_media::toolpath::refresh_media_tools();
    }
}

async fn settle_import_background_jobs(state: &AppState, job: &crate::jobs::JobRecord) {
    if let Some(result) = job.result.as_ref() {
        for key in ["proxy_job", "enrich_job"] {
            if let Some(id) = result[key].as_str() {
                wait_job(state, id, 120).await;
            }
        }
    }
}

async fn call(state: &AppState, verb: &str, args: Value) -> Value {
    let reply = dispatch(state, verb, args, test_actor()).await;
    assert!(reply.ok, "{verb}: {:?}", reply.error);
    reply.result.unwrap()
}

async fn first_asset(state: &AppState) -> String {
    let project = state.project.read().await;
    project
        .as_ref()
        .unwrap()
        .project
        .assets
        .keys()
        .next()
        .unwrap()
        .clone()
}

/// What an agent can read about the job after the event: the status reply and
/// the list reply, as text.
async fn status_and_list(state: &AppState, job_id: &str) -> String {
    let status = call(state, "jobs.status", json!({"job_id": job_id})).await;
    let list = call(state, "jobs.list", json!({})).await;
    format!("{status}\n{list}")
}

/// The job failed, its error is Cut's own text, and nothing from outside is
/// readable through `jobs.status` or `jobs.list`.
async fn assert_failed_without_outside_text(state: &AppState, job_id: &str, extra: &[&str]) {
    let job = wait_job(state, job_id, 180).await;
    assert_eq!(job.state, JobState::Failed, "{job:?}");
    let error = job.error.as_ref().expect("a failed job carries its error");
    assert!(
        !error.message.is_empty() && !error.cause.is_empty(),
        "{error:?}"
    );
    let seen = status_and_list(state, job_id).await;
    for needle in [STDERR_MARKER, PATH_MARKER, "os error"].iter().chain(extra) {
        assert!(
            !seen.contains(needle),
            "`{needle}` is readable from jobs.status/list: {seen}"
        );
    }
}

#[tokio::test]
async fn transcribe_failure_carries_no_helper_text() {
    let _env = lock_agent_cli_env();
    let helper = FakeHelper::new();
    let (_root, state) = project_without_sidecar("transcribe.mp4", 100).await;
    let _helper_env = helper.env();
    let asset = first_asset(&state).await;
    let started = call(&state, "media.transcribe", json!({"asset": asset})).await;
    assert_failed_without_outside_text(&state, started["job_id"].as_str().unwrap(), &[]).await;
}

#[tokio::test]
async fn perception_failure_carries_no_helper_text() {
    let _env = lock_agent_cli_env();
    let helper = FakeHelper::new();
    let (_root, state) = project_without_sidecar("perception.mp4", 100).await;
    let _helper_env = helper.env();
    let asset = first_asset(&state).await;
    let started = call(&state, "media.perception", json!({"asset": asset})).await;
    assert_failed_without_outside_text(&state, started["job_id"].as_str().unwrap(), &[]).await;
}

#[tokio::test]
async fn speaker_identification_runner_failure_carries_no_helper_text() {
    let _env = lock_agent_cli_env();
    let helper = FakeHelper::new();
    let (_root, state) = project_without_sidecar("diarize.mp4", 100).await;
    let _helper_env = helper.env();
    let asset = first_asset(&state).await;
    let started = call(&state, "media.diarize", json!({"asset": asset})).await;
    assert_failed_without_outside_text(&state, started["job_id"].as_str().unwrap(), &[]).await;
}

#[tokio::test]
async fn output_recheck_failure_carries_no_helper_text() {
    let _env = lock_agent_cli_env();
    let (_root, state) = project_without_sidecar("recheck.mp4", 100).await;
    let render = call(&state, "render.final", json!({"hardware": "off"})).await;
    let finished = wait_job(&state, render["job_id"].as_str().unwrap(), 180).await;
    assert_eq!(finished.state, JobState::Done, "{finished:?}");
    let render_id = finished.result.unwrap()["render_id"]
        .as_str()
        .unwrap()
        .to_string();
    let helper = FakeHelper::new();
    let _helper_env = helper.env();
    let started = call(&state, "verify.rerun", json!({"render_id": render_id})).await;
    assert_failed_without_outside_text(&state, started["job_id"].as_str().unwrap(), &[]).await;
}

#[tokio::test]
async fn reframe_subject_failure_carries_no_helper_text() {
    let _env = lock_agent_cli_env();
    let helper = FakeHelper::new();
    let (_root, state) = project_without_sidecar("reframe.mp4", 100).await;
    let _helper_env = helper.env();
    let started = call(&state, "render.reframe", json!({"aspect": "9:16"})).await;
    assert_failed_without_outside_text(&state, started["job_id"].as_str().unwrap(), &[]).await;
}

#[tokio::test]
async fn reframe_review_failure_carries_no_helper_text() {
    let _env = lock_agent_cli_env();
    let helper = FakeHelper::new();
    let (root, state) = project_without_sidecar("qc.mp4", 100).await;
    let exports = root.path().join("outcome.cutproj/exports");
    std::fs::create_dir_all(&exports).unwrap();
    std::fs::copy(
        make_clip(root.path(), "qc-source.mp4", 100),
        exports.join("reframe_900.mp4"),
    )
    .unwrap();
    let _helper_env = helper.env();
    let started = call(&state, "render.qc", json!({"reframe_id": "reframe_900"})).await;
    assert_failed_without_outside_text(&state, started["job_id"].as_str().unwrap(), &[]).await;
}

#[tokio::test]
async fn direct_contact_sheet_failure_carries_no_helper_text() {
    let _env = lock_agent_cli_env();
    let helper = FakeHelper::new();
    let (_root, state) = project_without_sidecar("direct.mp4", 100).await;
    let _helper_env = helper.env();
    let started = call(&state, "render.direct", json!({})).await;
    assert_failed_without_outside_text(&state, started["job_id"].as_str().unwrap(), &[]).await;
}

/// The project's `jobs` folder cannot be written: the import's own job record
/// cannot be saved. The failed analysis job and the `persistence_error` field
/// must not carry the operating system's words or a path.
#[tokio::test]
async fn unsaved_job_record_shows_fixed_text_and_an_error_kind() {
    let _env = lock_agent_cli_env();
    let root = tempfile::tempdir().unwrap();
    let _no_sidecar = SidecarEnv::without_python(root.path());
    let state = AppState::new();
    call(
        &state,
        "project.create",
        json!({"name": "outcome", "dir": root.path().join("outcome.cutproj")}),
    )
    .await;
    let jobs_dir = root.path().join("outcome.cutproj/jobs");
    std::fs::create_dir_all(&jobs_dir).unwrap();
    std::fs::set_permissions(&jobs_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::write(jobs_dir.join("probe"), b"x").is_ok() {
        // Running with rights that ignore the folder mode: nothing to test.
        std::fs::set_permissions(&jobs_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    let media = make_clip(root.path(), "unsaved.mp4", 100);
    let imported = call(&state, "media.import", json!({"path": media})).await;
    let job_id = imported["job_id"].as_str().unwrap().to_string();
    let job = wait_job(&state, &job_id, 60).await;
    let seen = {
        let list = call(&state, "jobs.list", json!({})).await;
        format!("{job:?}\n{list}")
    };
    std::fs::set_permissions(&jobs_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    settle_import_background_jobs(&state, &job).await;
    assert!(
        seen.contains("persistence_error"),
        "the field is shown: {seen}"
    );
    for needle in [
        "os error",
        "Permission denied",
        "outcome.cutproj",
        "write failed",
    ] {
        assert!(!seen.contains(needle), "`{needle}` is readable: {seen}");
    }
    assert!(
        seen.contains("PermissionDenied"),
        "the error kind is named: {seen}"
    );
}

/// What the saved record `jobs/<job_id>.json` holds, once it is written.
async fn saved_job_record(root: &std::path::Path, job_id: &str) -> String {
    let file = root
        .join("outcome.cutproj/jobs")
        .join(format!("{job_id}.json"));
    for _ in 0..100 {
        if let Ok(text) = std::fs::read_to_string(&file) {
            if text.contains("\"failed\"") {
                return text;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no saved failed record at {}", file.display());
}

/// A helper that exits with a status: Cut's phrase stays (without the native
/// status), the helper's words go; for the perception and the speaker route.
#[tokio::test]
async fn a_crashed_helper_keeps_cuts_phrase_without_status_or_stderr() {
    let _env = lock_agent_cli_env();
    for (verb, phrase) in [
        ("media.perception", "perception sidecar failed"),
        ("media.diarize", "speaker diarization failed"),
    ] {
        let helper = FakeHelper::new();
        let (_root, state) = project_without_sidecar("crash.mp4", 100).await;
        let _helper_env = helper.env();
        let asset = first_asset(&state).await;
        let started = call(&state, verb, json!({"asset": asset})).await;
        let job_id = started["job_id"].as_str().unwrap().to_string();
        assert_failed_without_outside_text(&state, &job_id, &["exit status", "exit code"]).await;
        let error = state.jobs.get(&job_id).unwrap().error.unwrap();
        assert_eq!(error.message, phrase, "{verb}: {error:?}");
    }
}

/// Speaker identification refuses an asset whose audio cannot be decoded (the
/// runner's exit 4). The runner's stderr ends with ffmpeg's words and a path;
/// Cut's reason and next step stay, those words do not (status, list, saved record).
#[tokio::test]
async fn speaker_identification_exit_four_keeps_cuts_reason_and_drops_the_stderr() {
    let _env = lock_agent_cli_env();
    let helper = FakeHelper::failing_with(4);
    let (root, state) = project_without_sidecar("diarize-four.mp4", 100).await;
    let _helper_env = helper.env();
    let asset = first_asset(&state).await;
    let started = call(&state, "media.diarize", json!({"asset": asset})).await;
    let job_id = started["job_id"].as_str().unwrap().to_string();
    assert_failed_without_outside_text(&state, &job_id, &[]).await;
    let error = state.jobs.get(&job_id).unwrap().error.unwrap();
    assert_eq!(error.code, "invalid_args", "{error:?}");
    assert!(
        error.message.contains("no audio that can be read"),
        "{error:?}"
    );
    assert!(
        error
            .suggested_action
            .as_deref()
            .unwrap_or("")
            .starts_with("Choose an asset that contains speech audio"),
        "{error:?}"
    );
    let saved = saved_job_record(root.path(), &job_id).await;
    for needle in [STDERR_MARKER, PATH_MARKER] {
        assert!(
            !saved.contains(needle),
            "`{needle}` is in the saved record: {saved}"
        );
    }
}

/// The helper answers successfully but not with a result: Cut's own sentence
/// "The analysis result could not be read" stays; the helper's words go.
#[tokio::test]
async fn a_malformed_helper_answer_keeps_cuts_message_and_fixes_the_cause() {
    let _env = lock_agent_cli_env();
    let helper = FakeHelper::answering_with_garbage();
    let (root, state) = project_without_sidecar("garbage.mp4", 100).await;
    let _helper_env = helper.env();
    let asset = first_asset(&state).await;
    let started = call(&state, "media.perception", json!({"asset": asset})).await;
    let job_id = started["job_id"].as_str().unwrap().to_string();
    assert_failed_without_outside_text(&state, &job_id, &["not json"]).await;
    let error = state.jobs.get(&job_id).unwrap().error.unwrap();
    assert_eq!(error.code, "sidecar", "{error:?}");
    assert_eq!(
        error.message, "The analysis result could not be read",
        "{error:?}"
    );
    assert!(
        error
            .suggested_action
            .as_deref()
            .unwrap_or("")
            .contains("Run the analysis again"),
        "{error:?}"
    );
    let saved = saved_job_record(root.path(), &job_id).await;
    for needle in [STDERR_MARKER, PATH_MARKER, "not json"] {
        assert!(
            !saved.contains(needle),
            "`{needle}` is in the saved record: {saved}"
        );
    }
}

/// A source whose name has pattern characters is probed literally before a
/// render; when that probe fails, its stderr and the path stay out of the
/// failed job and the error code stays.
#[tokio::test]
async fn a_pattern_name_source_whose_literal_probe_fails_carries_no_tool_text() {
    if run_with_private_home("dispatch::tests::helper_failed_job_text::a_pattern_name_source_whose_literal_probe_fails_carries_no_tool_text") {
        return;
    }
    let _env = lock_agent_cli_env();
    let (root, state) = project_without_sidecar("pattern%03d.mp4", 100).await;
    let real = cut_media::ffmpeg::ffprobe_bin();
    let tool = root.path().join("ffprobe-shim");
    let literal = real.to_string_lossy().replace('\'', "'\\''");
    std::fs::write(
        &tool,
        format!(
            "#!/bin/sh\nREAL='{literal}'\n# Only this project's literal format probe fails.\ncase \"$*\" in *'{project}'*format_name*) printf '%s\\n' '{STDERR_MARKER} {project}' >&2; exit 1;; esac\nexec \"$REAL\" \"$@\"\n",
            project = root.path().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    let ffprobe_env = FfprobeEnv::set(&tool);
    let reply = dispatch(
        &state,
        "render.final",
        json!({"hardware": "off"}),
        test_actor(),
    )
    .await;
    let job_id = reply
        .result
        .as_ref()
        .and_then(|r| r["job_id"].as_str())
        .unwrap_or_else(|| panic!("render.final refused: {:?}", reply.error))
        .to_string();
    let job = wait_job(&state, &job_id, 180).await;
    drop(ffprobe_env);
    let seen = status_and_list(&state, &job_id).await;
    assert_eq!(job.state, JobState::Failed, "{job:?}");
    let error = job.error.expect("a failed job carries its error");
    assert_eq!(error.code, "unreadable_media", "{error:?}");
    assert_eq!(
        error.message,
        "cannot safely read media file with pattern characters"
    );
    let root_text = root.path().display().to_string();
    for needle in [
        STDERR_MARKER,
        PATH_MARKER,
        "pattern%03d",
        root_text.as_str(),
    ] {
        assert!(
            !seen.contains(needle),
            "`{needle}` is readable from jobs.status/list: {seen}"
        );
    }
    let saved = saved_job_record(root.path(), &job_id).await;
    for needle in [STDERR_MARKER, root_text.as_str()] {
        assert!(
            !saved.contains(needle),
            "`{needle}` is in the saved record: {saved}"
        );
    }
}

/// A cold install: the resolver picked an absolute ffprobe location that holds
/// no file. The failed `media.import` job keeps Cut's own words (the tool name,
/// the code and the setup action) and none of the operating system's spawn
/// error, in `jobs.status`, `jobs.list` and the saved record. Cut's missing-tool
/// cause and its "the import was undone" note stay word for word.
#[tokio::test]
async fn a_failed_import_with_a_not_installed_ffprobe_carries_no_os_spawn_words() {
    if run_with_private_home("dispatch::tests::helper_failed_job_text::a_failed_import_with_a_not_installed_ffprobe_carries_no_os_spawn_words") {
        return;
    }
    let _env = lock_agent_cli_env();
    let (root, state) = project_without_sidecar("cold-install.mp4", 100).await;
    let second = super::render_check_outcome::make_clip(root.path(), "second.mp4", 100);
    // The up-front presence check is stubbed to pass (the resolver chose an
    // absolute location in a cold install); the selected file is not there
    // when the import job starts ffprobe.
    let absent = root.path().join(PATH_MARKER).join("ffprobe");
    let ffprobe_env = FfprobeEnv::set(&absent);
    let _present = crate::media_tool_gate::test_presence::features_missing(&[]);
    let reply = dispatch(
        &state,
        "media.import",
        json!({"path": second}),
        test_actor(),
    )
    .await;
    let job_id = reply
        .result
        .as_ref()
        .and_then(|r| r["job_id"].as_str())
        .unwrap_or_else(|| panic!("media.import refused: {:?}", reply.error))
        .to_string();
    let job = wait_job(&state, &job_id, 60).await;
    drop(ffprobe_env);
    let seen = status_and_list(&state, &job_id).await;
    assert_eq!(job.state, JobState::Failed, "{job:?}");
    let error = job.error.expect("a failed job carries its error");
    assert_eq!(error.code, "tool_missing", "{error:?}");
    assert_eq!(error.message, "ffprobe is not installed", "{error:?}");
    assert!(
        error
            .suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("system.set_ffmpeg")),
        "{error:?}"
    );
    let cuts_cause = format!(
        "{}; the import was undone",
        cut_media::tool_setup::missing_tool_error("ffprobe").cause
    );
    assert_eq!(error.cause, cuts_cause, "{error:?}");
    let saved = saved_job_record(root.path(), &job_id).await;
    for text in [&seen, &saved] {
        assert!(text.contains(&cuts_cause), "Cut's cause is missing: {text}");
        for needle in [PATH_MARKER, "os error", "No such file"] {
            assert!(!text.contains(needle), "`{needle}` is readable: {text}");
        }
    }
}

/// Saving the project file fails while `media.import` is writing the probe
/// back (`store.rs` write_project_json -> `update_asset` -> `jobs.fail`). The
/// failed record keeps Cut's own sentence "Could not save the project file";
/// the path and the operating system's words are not readable.
#[tokio::test]
async fn a_project_file_save_failure_keeps_cuts_sentence_without_path_or_os_words() {
    let _env = lock_agent_cli_env();
    let root = tempfile::tempdir().unwrap();
    let _no_sidecar = SidecarEnv::without_python(root.path());
    let project_dir = root.path().join("fx204r6-secret").join("outcome.cutproj");
    let state = AppState::new();
    call(
        &state,
        "project.create",
        json!({"name": "outcome", "dir": project_dir}),
    )
    .await;
    let media = make_clip(root.path(), "unsaved.mp4", 100);
    let imported = call(&state, "media.import", json!({"path": media})).await;
    let job_id = imported["job_id"].as_str().unwrap().to_string();
    // The import verb has saved the new asset; the job's own write-back comes
    // after its probe. From here the project folder takes no new files.
    std::fs::set_permissions(&project_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let job = wait_job(&state, &job_id, 60).await;
    let seen = status_and_list(&state, &job_id).await;
    std::fs::set_permissions(&project_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    settle_import_background_jobs(&state, &job).await;
    if job.state != JobState::Failed {
        // Running with rights that ignore the folder mode: nothing to test.
        return;
    }
    let error = job.error.as_ref().expect("a failed job carries its error");
    assert_eq!(
        error.message,
        "Could not save the project file. Cut was denied access to the file or folder",
        "{error:?}"
    );
    assert!(
        error.suggested_action.is_some() && error.code == "io",
        "{error:?}"
    );
    for needle in [
        "fx204r6-secret",
        "project.json",
        "os error",
        "Permission denied",
        "access was denied",
    ] {
        assert!(!seen.contains(needle), "`{needle}` is readable: {seen}");
    }
}
