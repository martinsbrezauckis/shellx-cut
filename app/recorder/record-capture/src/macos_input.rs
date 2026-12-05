//! ScreenCaptureKit input startup and its per-capture readiness observation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use record_core::{ClickPositionQuality, CursorCoordinateState, Result};
use screencapturekit::prelude::*;

use crate::input::{InputListener, InputSnapshot};
use crate::input_listener::InputObserver;
use crate::macos_window_clicks::WindowClickCapture;
use crate::surface_coordinates::{self, AbsoluteInputOutput, CaptureSurface};
use crate::CaptureConfig;

#[derive(Clone)]
pub(super) struct SourceInputChange {
    original_window_active: Arc<AtomicBool>,
    changed_pending: Arc<AtomicBool>,
    first_cut_ms: Arc<Mutex<Option<u64>>>,
}

impl SourceInputChange {
    pub(super) fn new(initial_window: bool) -> Self {
        Self {
            original_window_active: Arc::new(AtomicBool::new(initial_window)),
            changed_pending: Arc::new(AtomicBool::new(false)),
            first_cut_ms: Arc::new(Mutex::new(None)),
        }
    }

    pub(super) fn retire_original_window(&self) {
        self.original_window_active.store(false, Ordering::Release);
        self.changed_pending.store(true, Ordering::Release);
    }

    pub(super) fn restore_original_window(&self, selected_window: bool) {
        if self.cut().is_none() {
            self.original_window_active
                .store(selected_window, Ordering::Release);
            self.changed_pending.store(false, Ordering::Release);
        }
    }

    pub(super) fn confirm_cut(&self, compact_ms: u64) {
        if !self.changed_pending.load(Ordering::Acquire) {
            return;
        }
        self.first_cut_ms
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_or_insert(compact_ms);
    }

    fn cut(&self) -> Option<u64> {
        *self
            .first_cut_ms
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Arm Window input before SCK can deliver its first frame during startup.
pub(super) fn arm_window_start(
    window_clicks: Option<&WindowClickCapture>,
    cfg: &CaptureConfig,
) -> Option<Instant> {
    window_clicks.map(|owner| {
        let start = cfg
            .clock
            .as_ref()
            .map(crate::CaptureClock::start)
            .unwrap_or_else(Instant::now);
        owner.start(start);
        start
    })
}

/// Preserve Display/Region's post-acceptance clock and Window's pre-armed one.
/// Publish startup only after the same owned input listener has started.
pub(super) fn start(
    stream: &mut SCStream,
    cfg: &CaptureConfig,
    window_clicks: Option<WindowClickCapture>,
    window_start: Option<Instant>,
    source_change: &SourceInputChange,
) -> Result<(Instant, InputListener)> {
    let start = window_start.unwrap_or_else(|| {
        cfg.clock
            .as_ref()
            .map(crate::CaptureClock::start)
            .unwrap_or_else(Instant::now)
    });
    let gate = cfg
        .clock
        .as_ref()
        .and_then(crate::CaptureClock::pause_gate)
        .cloned();
    let observer: Option<InputObserver> = window_clicks.map(|owner| {
        owner.set_pause_gate(gate.clone());
        let original_window_active = source_change.original_window_active.clone();
        Box::new(move |event: &rdevin::Event, timestamp, _at| {
            if original_window_active.load(Ordering::Acquire) {
                owner.observe_event(event, timestamp);
            }
        }) as InputObserver
    });
    let capture_pointer = !cfg.omit_macos_pointer_events;
    let input_start =
        InputListener::start_macos(start, capture_pointer, cfg.capture_keys, gate, observer);
    let listener = match input_start {
        Ok(listener) => listener,
        Err(error) => {
            if let Some(gate) = cfg.clock.as_ref().and_then(crate::CaptureClock::pause_gate) {
                gate.closer().close_terminal_at(Instant::now());
            }
            let _ = stream.stop_capture();
            return Err(error);
        }
    };
    if !capture_pointer && !cfg.capture_keys {
        return Ok((start, listener));
    }
    if let Err(error) = listener.register_pause(cfg.clock.as_ref()) {
        if let Some(gate) = cfg.clock.as_ref().and_then(crate::CaptureClock::pause_gate) {
            gate.closer().close_terminal_at(Instant::now());
        }
        let _ = stream.stop_capture();
        return Err(error);
    }
    if let Some(readiness) = cfg.readiness.as_ref() {
        readiness.publish_input_hook_startup(listener.startup_observation(cfg.capture_keys));
    }
    Ok((start, listener))
}

/// A changed capture target has no proven cross-window click transform. Keep
/// all event times, but only the original source's verified coordinate span.
pub(super) fn map_finished(
    sealed: InputSnapshot,
    initial_window: Option<&WindowClickCapture>,
    initial_surface: Option<CaptureSurface>,
    source_change: &SourceInputChange,
    output: (u32, u32),
    duration_ms: u64,
) -> (
    AbsoluteInputOutput,
    Vec<record_core::ClickSample>,
    Vec<record_core::KeySample>,
) {
    let (cursor, mut clicks, scrolls, keys) = sealed;
    let Some(cut) = source_change.cut() else {
        let coordinates = match initial_window {
            Some(owner) => owner.finish(duration_ms, output, &mut clicks),
            None => surface_coordinates::map_rdevin_input(
                initial_surface,
                output.0,
                output.1,
                cursor,
                &mut clicks,
                scrolls,
            ),
        };
        return (coordinates, clicks, keys);
    };

    let mut before = clicks
        .iter()
        .filter(|click| click.t_ms < cut)
        .cloned()
        .collect::<Vec<_>>();
    let mut after = clicks
        .into_iter()
        .filter(|click| click.t_ms >= cut)
        .collect::<Vec<_>>();
    let mut coordinates = match initial_window {
        Some(owner) => owner.finish(cut, output, &mut before),
        None => surface_coordinates::map_rdevin_input(
            initial_surface,
            output.0,
            output.1,
            cursor
                .into_iter()
                .filter(|sample| sample.t_ms < cut)
                .collect(),
            &mut before,
            scrolls
                .into_iter()
                .filter(|sample| sample.t_ms < cut)
                .collect(),
        ),
    };
    let later_count = u32::try_from(after.len()).unwrap_or(u32::MAX);
    for click in &mut after {
        click.position_quality = ClickPositionQuality::Unavailable;
        click.x = 0.0;
        click.y = 0.0;
    }
    coordinates.correlation.unavailable_clicks = coordinates
        .correlation
        .unavailable_clicks
        .saturating_add(later_count);
    coordinates.correlation.state = if coordinates.correlation.exact_clicks > 0 && later_count > 0 {
        CursorCoordinateState::Approximate
    } else if coordinates.correlation.exact_clicks == 0 {
        CursorCoordinateState::Unavailable
    } else {
        coordinates.correlation.state
    };
    coordinates.correlation.detail = Some(
        "The screen source changed at a cut; later click positions have no verified coordinate mapping."
            .into(),
    );
    before.extend(after);
    (coordinates, before, keys)
}
