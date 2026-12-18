use super::{
    attach_cleanup_failure, current_render_process_control, finish_reader, finish_writer, pipes,
    read_capped, spawn_error, tool_missing, ManagedChild, RenderProcessControl, StdioSpec,
    DEFAULT_FOREGROUND_TIMEOUT, PROCESS_POLL,
};
use cut_core::CutError;
use std::process::{Command, Output};
use std::sync::mpsc;

/// Keep the prepared renderer on the calling thread. Only the writer can
/// block in write_all, so the owner can still stop a child that ignores stdin.
/// Unlike a sidecar request, every frame must be written, even on exit zero.
pub(in crate::ffmpeg) fn command_output_with_frames(
    command: &mut Command,
    mut frames: impl Iterator<Item = Result<Vec<u8>, CutError>>,
) -> Result<Output, CutError> {
    use std::io::Write;
    const CONTEXT: &str = "ffmpeg title encode";
    let control = current_render_process_control()
        .unwrap_or_else(|| RenderProcessControl::bounded(DEFAULT_FOREGROUND_TIMEOUT, || false));
    let mut child = ManagedChild::spawn_io(command, StdioSpec::PIPED, control.clone(), CONTEXT)?;
    let stdout = read_capped(child.take_stdout(CONTEXT)?, control.output_cap_bytes);
    let stderr = read_capped(child.take_stderr(CONTEXT)?, control.output_cap_bytes);
    let (send, receive) = mpsc::sync_channel::<Vec<u8>>(1);
    let (ready, request) = mpsc::sync_channel(1);
    let writer = pipes::start_writer_with(child.take_stdin(CONTEXT)?, move |stdin| {
        while ready.send(()).is_ok() {
            let Ok(frame) = receive.recv() else { break };
            stdin.write_all(&frame)?;
        }
        Ok(())
    });

    // A request arrives only once the previous frame is out of memory.
    let mut complete = false;
    let feed = (|| loop {
        control.check(CONTEXT)?;
        match request.recv_timeout(PROCESS_POLL) {
            Ok(()) => {
                let Some(frame) = frames.next() else {
                    complete = true;
                    break Ok(None);
                };
                if send.send(frame?).is_err() {
                    break Ok(None);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break Ok(None),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(status) = child.try_wait(CONTEXT)? {
                    break Ok(Some(status));
                }
            }
        }
    })();
    drop(send); // EOF lets ffmpeg finalize the movie.
    let status = match feed {
        Ok(Some(status)) => Ok(status),
        Ok(None) => child.wait(CONTEXT),
        Err(error) => {
            if let Err(cleanup) = child.stop_and_reap(CONTEXT) {
                attach_cleanup_failure(&error, &cleanup);
            }
            Err(error)
        }
    };
    let written = finish_writer(writer, &mut child, CONTEXT);
    let stdout = finish_reader(stdout, &mut child, CONTEXT);
    let stderr = finish_reader(stderr, &mut child, CONTEXT);
    let status = status?;
    // Prefer the encoder's diagnostics over a secondary broken pipe.
    if status.success() {
        written.map_err(|error| spawn_error(CONTEXT, error))?;
        if !complete {
            return Err(spawn_error(
                CONTEXT,
                "The encoder stopped before the last frame",
            ));
        }
    }
    tool_missing::output(
        command,
        status,
        stdout.map_err(|error| spawn_error(CONTEXT, error))?,
        stderr.map_err(|error| spawn_error(CONTEXT, error))?,
    )
}
