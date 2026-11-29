//! Serialize shell child creation with temporary launch-channel inheritance.
use std::io;
use std::process::{Child, Command, ExitStatus};
#[cfg(test)]
use std::process::{Output, Stdio};

#[cfg(any(windows, target_os = "macos"))]
static SPAWN_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn with_gate<T>(action: impl FnOnce() -> T) -> T {
    let _guard = SPAWN_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    action()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn with_gate<T>(action: impl FnOnce() -> T) -> T {
    action()
}

pub(crate) fn spawn(command: &mut Command) -> io::Result<Child> {
    with_gate(|| command.spawn())
}

pub(crate) fn status(command: &mut Command) -> io::Result<ExitStatus> {
    spawn(command)?.wait()
}

#[cfg(test)]
pub(crate) fn output(command: &mut Command) -> io::Result<Output> {
    // The current caller uses output's standard null/piped streams. Keep the
    // gate only around process creation, not the child's execution or wait.
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn(command)?.wait_with_output()
}
