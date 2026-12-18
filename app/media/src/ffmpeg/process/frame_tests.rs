use super::*;

#[test]
fn frame_stream_requires_every_write_and_preserves_encoder_diagnostics() {
    // More than the pipe can buffer. Do not generate any more frames once
    // the first write fails, even if the child reports a successful exit.
    for exit in [0, 3] {
        let mut command = Command::new("sh");
        command.args(["-c", &format!("echo 'encoder stopped' >&2; exit {exit}")]);
        let mut rendered = 0;
        let frames = (0..5).map(|_| {
            rendered += 1;
            Ok(vec![1; 4 * 1024 * 1024])
        });
        let result = command_output_with_frames(&mut command, frames);
        assert!(rendered <= 1);
        if exit == 0 {
            assert_eq!(result.unwrap_err().code, error_codes::FFMPEG);
        } else {
            let output = result.unwrap();
            assert_eq!(output.status.code(), Some(exit));
            assert_eq!(output.stderr, b"encoder stopped\n");
        }
    }
}

#[test]
fn frame_stream_cancellation_reaps_the_tree_with_a_blocked_write() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("blocked.pid");
    let cancelled = Arc::new(AtomicBool::new(false));
    let probe = cancelled.clone();
    let control = RenderProcessControl::bounded(Duration::from_secs(10), move || {
        probe.load(Ordering::Acquire)
    });
    let mut command = tree_command(&pid_file);
    let task = std::thread::spawn(move || {
        let frames = std::iter::once(Ok(vec![1; 4 * 1024 * 1024]));
        with_render_process_control(&control, || {
            command_output_with_frames(&mut command, frames)
        })
    });
    let pid = wait_for_pid(&pid_file);
    cancelled.store(true, Ordering::Release);
    assert_eq!(
        task.join().unwrap().unwrap_err().code,
        error_codes::RENDER_CANCELLED
    );
    assert_gone(pid);
}
