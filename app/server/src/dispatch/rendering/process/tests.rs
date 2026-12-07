use super::*;
use cut_core::error_codes;
use std::process::Command;
use std::time::Duration;

#[test]
fn preview_deadline_is_interactive() {
    assert!(
        FOREGROUND_FRAME_TIMEOUT <= Duration::from_secs(60),
        "a picture must not occupy a child for thirty minutes"
    );
}

#[test]
fn autopilot_timeout_names_the_running_export_and_how_to_stop_it() {
    let error = autopilot_wait_timeout("job_123");
    assert!(error.message.contains("still be running"));
    assert!(error.cause.contains("job_123"));
    let action = error.suggested_action.unwrap();
    assert!(action.contains("stop it"), "{action}");
    assert!(
        !action.contains("jobs.cancel") && !action.contains("jobs.status"),
        "{action}"
    );
    assert!(action.contains("job_123"));
}

fn wait_for_pid(path: &std::path::Path) -> i32 {
    for _ in 0..1000 {
        if let Ok(pid) = std::fs::read_to_string(path)
            .and_then(|text| text.trim().parse().map_err(std::io::Error::other))
        {
            return pid;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("fixture pid was not written: {}", path.display());
}

fn assert_gone(pid: i32) {
    for _ in 0..1000 {
        let result = unsafe { libc::kill(pid, 0) };
        if result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("foreground render child {pid} survived server shutdown");
}

#[test]
fn frame_owner_reaps_hanging_child_on_deadline_abandonment_and_project_change() {
    for reason in ["deadline", "abandoned", "project"] {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let scratch = dir.path().join("scratch");
        let shutdown = Arc::new(AtomicBool::new(false));
        let abandoned = Arc::new(AtomicBool::new(false));
        let generation = Arc::new(AtomicU64::new(0));
        let worker = std::thread::spawn({
            let pid_file = pid_file.clone();
            let scratch = scratch.clone();
            let abandoned = abandoned.clone();
            let generation = generation.clone();
            move || {
                run_frame_with_control(
                    shutdown,
                    abandoned,
                    generation,
                    0,
                    Duration::from_secs(2),
                    || {
                        let temp = tempfile::tempdir_in(scratch.parent().unwrap()).unwrap();
                        std::fs::write(temp.path().join("frame.jpg"), b"partial").unwrap();
                        std::fs::write(&scratch, temp.path().to_string_lossy().as_bytes()).unwrap();
                        let mut command = Command::new("sh");
                        command.env("CUT_TEST_PID_FILE", &pid_file);
                        command.args(["-c", "echo $$ > \"$CUT_TEST_PID_FILE\"; exec sleep 60"]);
                        cut_media::ffmpeg::run_bounded_command(&mut command, "frame fixture")
                            .map(|_| ())
                    },
                )
            }
        });
        let pid = wait_for_pid(&pid_file);
        if reason == "abandoned" {
            drop(CancelOnDrop(abandoned));
        } else if reason == "project" {
            generation.fetch_add(1, Ordering::AcqRel);
        }
        let error = worker.join().unwrap().unwrap_err();
        if reason == "deadline" {
            assert!(error.message.contains("timed out"), "{error:?}");
        } else {
            assert_eq!(error.code, error_codes::RENDER_CANCELLED);
        }
        assert_gone(pid);
        assert!(!std::path::Path::new(&std::fs::read_to_string(&scratch).unwrap()).exists());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_request_and_closing_project_stop_frame_children() {
    for close in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let state = crate::state::AppState::new();
        let path = root.path().join("frame.cutproj");
        let made = crate::dispatch::dispatch(
            &state,
            "project.create",
            serde_json::json!({"name":"frame","dir":path}),
            cut_core::Actor::system(),
        )
        .await;
        assert!(made.ok, "{:?}", made.error);
        let path = state.project.read().await.as_ref().unwrap().dir.clone();
        let export = if close {
            None
        } else {
            let job = state.jobs.create("render.final");
            let export_pid = root.path().join("export-pid");
            let jobs = state.jobs.clone();
            let id = job.job_id.clone();
            state.jobs.spawn(&job.job_id, async move {
                jobs.progress(&id, 0.1, None);
                let cancellation = crate::jobs::current_job_cancellation();
                let _ = super::super::run_blocking("export fixture", move || {
                    run_owned_render(cancellation, || {
                        let mut command = Command::new("sh");
                        command.env("CUT_TEST_PID_FILE", export_pid);
                        command.args(["-c", "echo $$ > \"$CUT_TEST_PID_FILE\"; exec sleep 60"]);
                        cut_media::ffmpeg::run_bounded_command(&mut command, "export fixture")
                            .map(|_| ())
                    })
                })
                .await;
            });
            let export_pid = root.path().join("export-pid");
            let pid = tokio::task::spawn_blocking(move || wait_for_pid(&export_pid))
                .await
                .unwrap();
            Some((job, pid))
        };
        let pid_file = root.path().join("pid");
        let task = tokio::spawn({
            let state = state.clone();
            let path = path.clone();
            let pid_file = pid_file.clone();
            async move {
                let generation = state.frame_generation();
                run_frame(&state, &path, generation, "frame fixture", move || {
                    let mut command = Command::new("sh");
                    command.env("CUT_TEST_PID_FILE", pid_file);
                    command.args(["-c", "echo $$ > \"$CUT_TEST_PID_FILE\"; exec sleep 60"]);
                    cut_media::ffmpeg::run_bounded_command(&mut command, "frame fixture")
                        .map(|_| ())
                })
                .await
            }
        });
        let pid = tokio::task::spawn_blocking(move || wait_for_pid(&pid_file))
            .await
            .unwrap();
        if close {
            let closed = crate::dispatch::dispatch(
                &state,
                "project.close",
                serde_json::json!({}),
                cut_core::Actor::system(),
            )
            .await;
            assert!(closed.ok, "{:?}", closed.error);
            assert_eq!(
                task.await.unwrap().unwrap_err().code,
                error_codes::RENDER_CANCELLED
            );
        } else {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        }
        tokio::task::spawn_blocking(move || assert_gone(pid))
            .await
            .unwrap();
        if let Some((export, pid)) = export {
            assert!(matches!(
                state.jobs.get(&export.job_id).unwrap().state,
                crate::jobs::JobState::Running
            ));
            assert_eq!(
                unsafe { libc::kill(pid, 0) },
                0,
                "the export child must still be running"
            );
            assert!(state.jobs.abort(&export.job_id).await.unwrap());
            tokio::task::spawn_blocking(move || assert_gone(pid))
                .await
                .unwrap();
        }
    }
}

#[tokio::test]
async fn old_frame_request_cannot_start_after_same_project_is_reopened() {
    let root = tempfile::tempdir().unwrap();
    let state = crate::state::AppState::new();
    let path = root.path().join("frame.cutproj");
    let made = crate::dispatch::dispatch(
        &state,
        "project.create",
        serde_json::json!({"name":"frame","dir":path}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(made.ok, "{:?}", made.error);
    let generation = state.frame_generation();
    let closed = crate::dispatch::dispatch(
        &state,
        "project.close",
        serde_json::json!({}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(closed.ok, "{:?}", closed.error);
    let opened = crate::dispatch::dispatch(
        &state,
        "project.open",
        serde_json::json!({"path":path}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(opened.ok, "{:?}", opened.error);
    let error = run_frame::<()>(&state, &path, generation, "frame fixture", || {
        panic!("stale request started")
    })
    .await
    .unwrap_err();
    assert_eq!(error.code, error_codes::RENDER_CANCELLED);
}

#[test]
fn damaged_looped_picture_deadline_reaps_children_and_returns_preview_slots() {
    let dir = tempfile::tempdir().unwrap();
    let state = crate::state::AppState::new();
    let mut workers = Vec::new();
    for slot in 0..2 {
        let permit = state
            .frame_render_limiter
            .clone()
            .try_acquire_owned()
            .unwrap();
        let pid_file = dir.path().join(format!("picture-{slot}.pid"));
        workers.push(std::thread::spawn(move || {
            let _permit = permit;
            let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../media/tests/fixtures/original-still.png");
            let mut command = Command::new("sh");
            command.env("CUT_TEST_PID_FILE", &pid_file);
            command.args([
                "-c",
                "echo $$ > \"$CUT_TEST_PID_FILE\"; exec \"$@\"",
                "picture-fixture",
            ]);
            command.arg(cut_media::ffmpeg::ffmpeg_bin());
            command.args(["-nostdin", "-v", "error", "-loop", "1"]);
            cut_media::ffmpeg::push_ffmpeg_literal_input(&mut command, &source).unwrap();
            command.args(["-frames:v", "1", "-f", "null", "-"]);
            let control =
                cut_media::ffmpeg::OwnedProcessControl::bounded(Duration::from_secs(2), || false);
            let started = std::time::Instant::now();
            let result = cut_media::ffmpeg::run_owned_command(
                &mut command,
                &control,
                "looped damaged picture",
            );
            let error = result.unwrap_err();
            assert!(error.message.contains("timed out"), "{error:?}");
            let pid = wait_for_pid(&pid_file);
            assert_gone(pid);
            println!(
                "damaged looped picture pid {pid} reaped after {:?}: {}",
                started.elapsed(),
                error.message
            );
        }));
    }
    assert_eq!(state.frame_render_limiter.available_permits(), 0);
    for worker in workers {
        worker.join().unwrap();
    }
    let first = state
        .frame_render_limiter
        .clone()
        .try_acquire_owned()
        .unwrap();
    let second = state
        .frame_render_limiter
        .clone()
        .try_acquire_owned()
        .unwrap();
    drop((first, second));
    assert_eq!(state.frame_render_limiter.available_permits(), 2);
}

#[test]
fn server_shutdown_reaps_direct_foreground_render_tree() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("foreground-render.pid");
    let shutdown = Arc::new(AtomicBool::new(false));
    let task = std::thread::spawn({
        let shutdown = shutdown.clone();
        let pid_file = pid_file.clone();
        move || {
            run_frame_with_control(
                shutdown,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicU64::new(0)),
                0,
                Duration::from_secs(60),
                || {
                    let mut command = Command::new("sh");
                    command.env("CUT_TEST_PID_FILE", &pid_file);
                    command.args([
                    "-c",
                    "sleep 60 & child=$!; printf '%s' \"$child\" > \"$CUT_TEST_PID_FILE\"; wait \"$child\"",
                ]);
                    cut_media::ffmpeg::run_bounded_command(
                        &mut command,
                        "foreground render fixture",
                    )
                    .map(|_| ())
                },
            )
        }
    });
    let pid = wait_for_pid(&pid_file);
    shutdown.store(true, Ordering::Release);
    let error = task.join().unwrap().unwrap_err();
    assert_eq!(error.code, error_codes::RENDER_CANCELLED);
    assert_gone(pid);
}

#[test]
fn autopilot_wait_ended_is_not_a_true_failure() {
    let jobs = crate::jobs::JobManager::new(crate::events::EventBus::new());
    let job = jobs.create("autopilot");
    jobs.fail(&job.job_id, autopilot_wait_timeout("job_123"));
    let record = serde_json::to_value(jobs.get(&job.job_id).unwrap()).unwrap();
    assert_eq!(record["outcome_reason"], "wait_ended");
    assert!(record["error"]["message"]
        .as_str()
        .unwrap()
        .contains("job_123"));
}
