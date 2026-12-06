//! Platform start of an owned child: the macOS helper (close-on-exec default
//! and close-on-exec media pipes) or the standard spawn elsewhere.

use super::child::spawn_error;
#[cfg(not(target_os = "macos"))]
use super::tree;
use super::RenderProcessControl;
use cut_core::CutError;
use std::io;
#[cfg(not(target_os = "macos"))]
use std::process::Child;
#[cfg(not(target_os = "macos"))]
use std::process::Stdio;
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};

#[derive(Clone, Copy)]
pub enum StdioMode {
    Inherit,
    Null,
    Piped,
}

#[cfg(not(target_os = "macos"))]
impl StdioMode {
    fn into_std(self) -> Stdio {
        match self {
            Self::Inherit => Stdio::inherit(),
            Self::Null => Stdio::null(),
            Self::Piped => Stdio::piped(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct StdioSpec {
    pub stdin: StdioMode,
    pub stdout: StdioMode,
    pub stderr: StdioMode,
}

impl StdioSpec {
    pub const INHERIT: Self = Self {
        stdin: StdioMode::Inherit,
        stdout: StdioMode::Inherit,
        stderr: StdioMode::Inherit,
    };
    /// Null stdin, captured stdout and stderr.
    pub const OUTPUT: Self = Self {
        stdin: StdioMode::Null,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Piped,
    };
    pub const PIPED: Self = Self {
        stdin: StdioMode::Piped,
        stdout: StdioMode::Piped,
        stderr: StdioMode::Piped,
    };
}

#[cfg(target_os = "macos")]
pub(super) struct SpawnedChild(pub(super) super::macos_spawn::MacosChild);

#[cfg(not(target_os = "macos"))]
pub(super) struct SpawnedChild(pub(super) Child);

impl SpawnedChild {
    pub(super) fn id(&self) -> u32 {
        self.0.id()
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.0.try_wait()
    }

    pub(super) fn wait(&mut self) -> io::Result<ExitStatus> {
        self.0.wait()
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        self.0.kill()
    }

    pub(super) fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.0.stdin.take()
    }

    pub(super) fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.0.stdout.take()
    }

    pub(super) fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.0.stderr.take()
    }
}

pub(super) fn spawn_platform_child(
    command: &mut Command,
    stdio: StdioSpec,
    control: &RenderProcessControl,
    context: &str,
) -> Result<SpawnedChild, CutError> {
    #[cfg(target_os = "macos")]
    {
        // A just-written program can be briefly busy (see process_start).
        let child = crate::process_start::retry_busy_start(|| {
            super::macos_spawn::spawn_command(command, stdio, Some(0), control.clean_env)
        })
        .map_err(|error| {
            super::tool_missing::spawn_error(command, &error)
                .unwrap_or_else(|| spawn_error(context, error))
        })?;
        Ok(SpawnedChild(child))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = control;
        command
            .stdin(stdio.stdin.into_std())
            .stdout(stdio.stdout.into_std())
            .stderr(stdio.stderr.into_std());
        tree::configure(command).map_err(|error| spawn_error(context, error))?;
        let child =
            crate::process_start::retry_busy_start(|| command.spawn()).map_err(|error| {
                super::tool_missing::spawn_error(command, &error)
                    .unwrap_or_else(|| spawn_error(context, error))
            })?;
        Ok(SpawnedChild(child))
    }
}
