//! Direct-child lifetime and cleanup diagnostics.

use super::spawned::{spawn_platform_child, SpawnedChild, StdioSpec};
use super::{tree, RenderProcessControl, PROCESS_POLL, STOP_GRACE};
use cut_core::{error_codes, CutError};
use std::io;
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

// A killed process can remain stuck in kernel exit (seen on virtual macOS).
const REAP_GRACE: Duration = Duration::from_secs(5);

#[cfg(all(test, unix))]
#[path = "child_tests.rs"]
mod tests;

pub(super) struct ManagedChild {
    // None means ownership was transferred to the detached reaper, not reaped.
    child: Option<SpawnedChild>,
    #[cfg(test)]
    skip_stop: bool,
    pub(super) tree: tree::ProcessTree,
    control: RenderProcessControl,
    reaped: bool,
    tree_closed: bool,
}

impl ManagedChild {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn spawn(
        command: &mut Command,
        control: RenderProcessControl,
        context: &str,
    ) -> Result<Self, CutError> {
        Self::spawn_io(command, StdioSpec::INHERIT, control, context)
    }

    pub(super) fn spawn_io(
        command: &mut Command,
        stdio: StdioSpec,
        control: RenderProcessControl,
        context: &str,
    ) -> Result<Self, CutError> {
        control.check(context)?;
        let mut child = spawn_platform_child(command, stdio, &control, context)?;
        let tree = match tree::ProcessTree::establish(child.id()) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill();
                let _ = reap_stopped_child(&mut Some(child));
                return Err(spawn_error("claim ffmpeg process tree", error));
            }
        };
        Ok(Self {
            child: Some(child),
            #[cfg(test)]
            skip_stop: SKIP_STOP_FOR_TEST.with(|skip| skip.get()),
            tree,
            control,
            reaped: false,
            tree_closed: false,
        })
    }

    pub(super) fn take_stdout(&mut self, context: &str) -> Result<ChildStdout, CutError> {
        self.child
            .as_mut()
            .and_then(SpawnedChild::take_stdout)
            .ok_or_else(|| CutError::new(error_codes::FFMPEG, "ffmpeg stdout unavailable", context))
    }

    pub(super) fn take_stdin(&mut self, context: &str) -> Result<ChildStdin, CutError> {
        self.child
            .as_mut()
            .and_then(SpawnedChild::take_stdin)
            .ok_or_else(|| CutError::new(error_codes::FFMPEG, "ffmpeg stdin unavailable", context))
    }

    pub(super) fn take_stderr(&mut self, context: &str) -> Result<ChildStderr, CutError> {
        self.child
            .as_mut()
            .and_then(SpawnedChild::take_stderr)
            .ok_or_else(|| CutError::new(error_codes::FFMPEG, "ffmpeg stderr unavailable", context))
    }

    pub(super) fn try_wait(&mut self, context: &str) -> Result<Option<ExitStatus>, CutError> {
        let child = self
            .child
            .as_mut()
            .ok_or_else(|| spawn_error(context, handed_off_error()))?;
        #[cfg(unix)]
        let ready = self
            .tree
            .exit_ready(child.id())
            .map_err(|error| spawn_error(context, error))?;
        #[cfg(windows)]
        let ready = self
            .tree
            .exit_ready(&mut child.0)
            .map_err(|error| spawn_error(context, error))?;
        if !ready {
            return Ok(None);
        }
        self.tree
            .close_after_exit()
            .map_err(|error| spawn_error("close ffmpeg process tree", error))?;
        self.tree_closed = true;
        let status = child
            .try_wait()
            .map_err(|error| spawn_error(context, error))?
            .ok_or_else(|| {
                spawn_error(
                    context,
                    io::Error::other("exited ffmpeg child was unavailable for reap"),
                )
            })?;
        self.reaped = true;
        Ok(Some(status))
    }

    pub(super) fn wait(&mut self, context: &str) -> Result<ExitStatus, CutError> {
        loop {
            if let Err(error) = self.control.check(context) {
                if let Err(cleanup) = self.stop_and_reap(context) {
                    attach_cleanup_failure(&error, &cleanup);
                }
                return Err(error);
            }
            if let Some(status) = self.try_wait(context)? {
                return Ok(status);
            }
            thread::sleep(PROCESS_POLL);
        }
    }

    pub(super) fn stop_and_reap(&mut self, context: &str) -> io::Result<()> {
        let child = self.child.as_mut().ok_or_else(handed_off_error)?;
        let _ = child.take_stdin();
        #[cfg(not(test))]
        let skip_stop = false;
        #[cfg(test)]
        let skip_stop = self.skip_stop;
        let exited_before_soft_stop = self.wait_for_grace().unwrap_or(false);
        let soft = if exited_before_soft_stop || skip_stop {
            None
        } else {
            self.tree.soft_stop().err()
        };
        let exited_after_soft_stop =
            exited_before_soft_stop || self.wait_for_grace().unwrap_or(false);
        let hard = if skip_stop {
            None
        } else if exited_after_soft_stop {
            self.tree.close_after_exit().err()
        } else {
            self.tree.hard_stop().err()
        };
        self.tree_closed = hard.is_none();
        let kill = if skip_stop {
            None
        } else {
            self.child
                .as_mut()
                .ok_or_else(handed_off_error)?
                .kill()
                .err()
                .filter(|error| error.kind() != io::ErrorKind::InvalidInput)
        };
        let wait = reap_stopped_child(&mut self.child).err();
        self.reaped = wait.is_none();
        combine_cleanup(context, soft, hard, kill, wait)
    }

    fn wait_for_grace(&mut self) -> io::Result<bool> {
        let until = Instant::now() + STOP_GRACE;
        while Instant::now() < until {
            let child = self.child.as_mut().ok_or_else(handed_off_error)?;
            #[cfg(unix)]
            let ready = self.tree.exit_ready(child.id())?;
            #[cfg(windows)]
            let ready = self.tree.exit_ready(&mut child.0)?;
            if ready {
                return Ok(true);
            }
            thread::sleep(PROCESS_POLL);
        }
        Ok(false)
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        if self.child.is_some() && (!self.reaped || !self.tree_closed) {
            let _ = self.stop_and_reap("drop ffmpeg process owner");
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Test seam: the next reaper start on this thread fails as if the system
    /// could not create another thread.
    pub(super) static REAPER_START_FAILS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
    /// Test seam: newly spawned `ManagedChild` instances skip process/signal
    /// stop so cleanup reaches `reap_stopped_child` deterministically.
    pub(super) static SKIP_STOP_FOR_TEST: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

fn start_reaper(work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    #[cfg(test)]
    if REAPER_START_FAILS.with(|fails| fails.get()) {
        return Err(io::Error::other("forced reaper start failure"));
    }
    thread::Builder::new()
        .name("ffmpeg-child-reaper".into())
        .spawn(work)
        .map(drop)
}

fn handed_off_error() -> io::Error {
    io::Error::other("ffmpeg child is owned by the background reaper")
}

/// Never block the owner on a child stuck in exit, even during failed spawn cleanup.
fn reap_stopped_child(slot: &mut Option<SpawnedChild>) -> io::Result<()> {
    let child = slot.as_mut().ok_or_else(handed_off_error)?;
    let until = Instant::now() + REAP_GRACE;
    let error = loop {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) if Instant::now() < until => thread::sleep(PROCESS_POLL),
            Ok(None) => {
                break io::Error::other(format!(
                    "program with pid {} did not finish exiting after it was stopped",
                    child.id()
                ));
            }
            Err(error) => break error,
        }
    };
    // Only the detached thread may wait without a deadline. The child moves to
    // it only after the thread has started: if it cannot start, the child stays
    // in the slot, so this owner (a later cleanup or Drop) still holds it and
    // can try again instead of losing an unreaped process. Once handed off,
    // Drop and later calls see an empty slot and cannot double-wait or retry
    // tree signals.
    let (handoff, receive) = mpsc::sync_channel::<SpawnedChild>(1);
    start_reaper(move || {
        if let Ok(mut child) = receive.recv() {
            let _ = child.wait();
        }
    })
    .map_err(|spawn| io::Error::other(format!("{error}; start child reaper: {spawn}")))?;
    if let Some(child) = slot.take() {
        if let Err(mpsc::SendError(child)) = handoff.send(child) {
            *slot = Some(child);
        }
    }
    Err(error)
}

/// Record that stopping the child failed while `error` (a timeout, a stall or
/// a cancel) was being returned. The operating system's words go to the engine
/// log only: `error` keeps Cut's own cause, code and action word for word, and
/// holds no outside text, so no provenance flag is set on it.
pub fn attach_cleanup_failure(error: &CutError, cleanup: &io::Error) {
    tracing::warn!(
        code = error.code.as_str(),
        cause = error.cause.as_str(),
        %cleanup,
        "stopping the media process failed after the operation was stopped"
    );
}

pub(super) fn spawn_error(context: &str, error: impl std::fmt::Display) -> CutError {
    CutError::new(
        error_codes::FFMPEG,
        format!("{context} failed"),
        error.to_string(),
    )
    .with_outside_detail()
    .with_outside_cause()
    .with_suggested_action("Check the reported error and try the task again.")
}

pub(super) fn exit_error(status: ExitStatus, stderr: &[u8]) -> CutError {
    let text = String::from_utf8_lossy(stderr);
    let tail: String = text
        .chars()
        .skip(text.chars().count().saturating_sub(2000))
        .collect();
    CutError::new(
        error_codes::FFMPEG,
        "ffmpeg exited with an error",
        format!("The media task ended with {status}: {tail}"),
    )
    .with_outside_detail()
    .with_outside_cause()
    .with_suggested_action("Check the source media and try the task again; if it still fails, report the details shown.")
}

fn combine_cleanup(
    context: &str,
    soft: Option<io::Error>,
    hard: Option<io::Error>,
    kill: Option<io::Error>,
    wait: Option<io::Error>,
) -> io::Result<()> {
    let errors: Vec<_> = [
        ("graceful tree stop", soft),
        ("hard tree stop", hard),
        ("direct child kill", kill),
        ("direct child wait", wait),
    ]
    .into_iter()
    .filter_map(|(label, error)| error.map(|error| format!("{label}: {error}")))
    .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{context}: {}",
            errors.join("; ")
        )))
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn attach_cleanup_failure_leaves_the_error_as_cut_wrote_it() {
        let error = CutError::new(
            error_codes::FFMPEG,
            "operation timed out",
            "ffmpeg render: the operation-wide deadline elapsed",
        );
        let before = error.clone();
        attach_cleanup_failure(&error, &io::Error::other("forced reaper start failure"));
        assert_eq!(error, before);
        assert!(!error.outside_detail && error.marker.is_none());
    }
}
