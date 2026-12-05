//! Owned Linux input-route selection: stoppable X11 RECORD or existing Wayland evdev.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use record_core::{error_codes, RecordError, Result};

use crate::input;

pub(super) fn note_unavailable(correlation: &mut record_core::CursorCorrelation) {
    correlation.detail = Some(
        "Input events unavailable: the desktop could not provide every input source with readable, reliable event times; relative pointer, button, scroll and key capture may be incomplete; screen cursor metadata may still be present"
            .into(),
    );
}

/// Both Linux input routes remain owned. X11 uses the maintained rdevin RECORD
/// listener; Wayland deliberately keeps its existing evdev owner unchanged.
pub(super) enum LinuxInputListener {
    Evdev(crate::input_evdev::EvdevListener),
    Rdevin(input::InputListener),
}

impl LinuxInputListener {
    pub(super) fn input_unavailable(&self) -> bool {
        matches!(self, Self::Evdev(listener) if !listener.has_readers() || listener.pause_timestamps_failed())
    }

    pub(super) fn startup_observation(&self, capture_keys: bool) -> crate::InputHookStartup {
        match self {
            Self::Evdev(_) => crate::InputHookStartup::wayland_evdev(capture_keys),
            Self::Rdevin(listener) => listener.startup_observation(capture_keys),
        }
    }

    pub(super) fn finish(
        self,
        duration_ms: u64,
    ) -> Result<(
        crate::input_evdev::EvdevSnapshot,
        Option<crate::cursor_correlation::EvdevEvidence>,
    )> {
        match self {
            Self::Evdev(listener) => listener
                .seal_with_evidence(duration_ms)
                .map(|(snapshot, evidence)| (snapshot, Some(evidence))),
            Self::Rdevin(listener) => listener.seal(duration_ms).map(|snapshot| (snapshot, None)),
        }
    }
}

#[cfg(test)]
pub(super) fn start(
    use_evdev: bool,
    start: Instant,
    external_stop: Arc<AtomicBool>,
    capture_keys: bool,
    screen_width: u32,
    screen_height: u32,
    readiness: Option<&crate::CaptureReadiness>,
) -> Result<LinuxInputListener> {
    start_with_clock(
        (use_evdev, None),
        start,
        external_stop,
        capture_keys,
        screen_width,
        screen_height,
        readiness,
    )
}

pub(super) fn start_with_clock(
    (use_evdev, clock): (bool, Option<&crate::CaptureClock>),
    start: Instant,
    external_stop: Arc<AtomicBool>,
    capture_keys: bool,
    screen_width: u32,
    screen_height: u32,
    readiness: Option<&crate::CaptureReadiness>,
) -> Result<LinuxInputListener> {
    let gate = clock.and_then(crate::CaptureClock::pause_gate).cloned();
    let listener = if use_evdev {
        LinuxInputListener::Evdev(crate::input_evdev::spawn_evdev_listener_with_pause_gate(
            start,
            external_stop,
            capture_keys,
            screen_width,
            screen_height,
            gate,
        ))
    } else {
        LinuxInputListener::Rdevin(input::InputListener::start_with_pause_gate(
            start,
            capture_keys,
            gate,
        )?)
    };
    if let LinuxInputListener::Evdev(evdev) = &listener {
        validate_pause_input(capture_keys, evdev.pause_timestamps_failed())?;
    }
    if listener.input_unavailable() {
        if let Some(readiness) = readiness {
            readiness.publish_input_hook_startup(crate::InputHookStartup {
                state: crate::InputHookStartupState::Unavailable,
                reason: Some(crate::InputHookStartupReason::StartupFailed),
                ..crate::InputHookStartup::wayland_evdev(capture_keys)
            });
        }
        if capture_keys {
            return Err(RecordError::new(
                error_codes::CAPTURE,
                "keystroke capture cannot start on this Wayland desktop",
                "/dev/input is not readable; Show keystrokes needs input-device access",
            )
            .with_action("turn off Show keystrokes, or add your user to the input group with sudo usermod -aG input $USER and sign in again"));
        }
    } else if let Some(readiness) = readiness {
        readiness.publish_input_hook_startup(listener.startup_observation(capture_keys));
    }
    match &listener {
        LinuxInputListener::Rdevin(listener) => listener.register_pause(clock)?,
        LinuxInputListener::Evdev(listener) => {
            crate::input_listener::pause_handle::register(clock, |gate| {
                listener.pause_handle(gate)
            })?
        }
    }
    Ok(listener)
}

pub(super) fn validate_pause_input(capture_keys: bool, timestamps_failed: bool) -> Result<()> {
    if capture_keys && timestamps_failed {
        return Err(RecordError::new(
            error_codes::CAPTURE,
            "Keystrokes could not be recorded with pause and resume on this desktop",
            "An input device could not provide reliable event times",
        ).with_action("Turn off Show keystrokes, or use a desktop with reliable input-device timestamps and start another recording."));
    }
    Ok(())
}

pub(super) fn stop(clock: Option<&crate::CaptureClock>, stop: &AtomicBool) {
    clock
        .unwrap_or(&crate::CaptureClock::new())
        .stop_capture_at(stop, Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CaptureReadiness, InputHookBackend, InputHookStartupReason, InputHookStartupState,
    };

    #[test]
    fn unreadable_wayland_input_keeps_plain_video_start_but_refuses_opted_in_keys() {
        if crate::input_evdev::evdev_readable() {
            return; // This case requires a desktop account without input-device access.
        }
        let readiness = CaptureReadiness::default();
        let start_time = Instant::now();
        let stop = Arc::new(AtomicBool::new(false));
        let plain = start(
            true,
            start_time,
            stop.clone(),
            false,
            1920,
            1080,
            Some(&readiness),
        );
        assert!(
            plain.is_ok(),
            "screen and sound can start without input events"
        );
        let observation = readiness.input_hook_startup();
        assert_eq!(observation.state, InputHookStartupState::Unavailable);
        assert_eq!(observation.backend, InputHookBackend::WaylandEvdev);
        assert_eq!(
            observation.reason,
            Some(InputHookStartupReason::StartupFailed)
        );
        assert!(!observation.capture_keys);
        readiness.mark_first_screen_frame_delivered();
        assert!(readiness.status().ready);
        let _ = plain.unwrap().finish(1);

        let keys = start(true, start_time, stop, true, 1920, 1080, None);
        assert!(keys.is_err(), "opted-in keys need readable input devices");
    }
}
