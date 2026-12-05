//! Bounded finite-command owner for passive recorder doctor probes.

use std::process::{Command, Output};
use std::time::Duration;

const DOCTOR_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// A doctor must remain best-effort, but a missing/blocked desktop service may
/// not leave its probe running. Tool absence, nonzero status, and ownership
/// failure all stay non-green evidence at the caller; this helper only owns
/// the finite process tree and its pipes.
pub(super) fn output(command: &mut Command, context: &str) -> Option<Output> {
    let control = cut_media::ffmpeg::OwnedProcessControl::bounded(DOCTOR_PROBE_TIMEOUT, || false);
    cut_media::ffmpeg::run_owned_command(command, &control, context).ok()
}

#[cfg(all(target_os = "linux", feature = "capture-linux"))]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum GstreamerProbeFailure {
    Unavailable,
    TimedOut,
}

#[cfg(all(target_os = "linux", feature = "capture-linux"))]
pub(super) fn gstreamer_output(command: &mut Command) -> Result<Output, GstreamerProbeFailure> {
    // The isolated scanner needed 7.27 seconds on a cold disk. Give it time
    // to read its libraries and build the registry while keeping Check bounded.
    let control =
        cut_media::ffmpeg::OwnedProcessControl::bounded(Duration::from_secs(15), || false);
    cut_media::ffmpeg::run_owned_command(command, &control, "probe GStreamer recording libraries")
        .map_err(|error| {
            // The owned process reports its deadline separately from spawn and pipe errors.
            if error.message == "operation timed out" {
                GstreamerProbeFailure::TimedOut
            } else {
                GstreamerProbeFailure::Unavailable
            }
        })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn doctor_probe_timeout_reaps_the_command() {
        let started = std::time::Instant::now();
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 60"]);
        assert!(output(&mut command, "test doctor probe").is_none());
        assert!(started.elapsed() < Duration::from_secs(4));
    }
}
