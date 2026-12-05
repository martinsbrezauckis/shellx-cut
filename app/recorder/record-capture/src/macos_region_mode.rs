//! Stop a selected-area take when its exact native display geometry changes.

use core_graphics::display::CGDisplay;
use screencapturekit::cm::CMSampleBuffer;
use screencapturekit::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::macos_region_terminal::RegionTerminalSink;
use crate::macos_screen_writer::ScreenWriter;

#[derive(Clone, Debug, Eq, PartialEq)]
struct DisplayFacts {
    identity: [u32; 4],
    mode_id: i32,
    mode_points: (u64, u64),
    mode_pixels: (u64, u64),
    live_pixels: (u64, u64),
    bounds: [u64; 4],
    rotation: u64,
    refresh_rate: u64,
    pixel_encoding: String,
}

#[derive(Clone, Copy)]
struct FrameContract {
    scale: f64,
    screen: [f64; 4],
    content: [f64; 4],
}

impl FrameContract {
    fn new(
        facts: &DisplayFacts,
        frame: screencapturekit::cg::CGRect,
        source: crate::macos_region_plan::MacosLogicalSourceRect,
        output: (u32, u32),
    ) -> Option<Self> {
        let native = facts.backing_pixels()?;
        let parent_scale_x = f64::from(native.0) / frame.size.width;
        let parent_scale_y = f64::from(native.1) / frame.size.height;
        let crop_scale_x = f64::from(output.0) / source.width;
        let crop_scale_y = f64::from(output.1) / source.height;
        let scale = parent_scale_x;
        if !scale.is_finite()
            || scale <= 0.0
            || [parent_scale_y, crop_scale_x, crop_scale_y]
                .into_iter()
                .any(|other| !other.is_finite() || (other - scale).abs() > 0.000001)
        {
            return None;
        }
        let screen = [
            frame.origin.x + source.x,
            frame.origin.y + source.y,
            source.width,
            source.height,
        ];
        let content = [0.0, 0.0, source.width, source.height];
        screen
            .into_iter()
            .chain(content)
            .all(f64::is_finite)
            .then_some(Self {
                scale,
                screen,
                content,
            })
    }

    fn matches(self, sample: &CMSampleBuffer) -> bool {
        let Some(info) = sample.frame_info() else {
            return false;
        };
        let near = |observed: Option<f64>, expected: f64, tolerance: f64| {
            observed.is_some_and(|value| value.is_finite() && (value - expected).abs() <= tolerance)
        };
        let rect_matches = |actual: Option<screencapturekit::cg::CGRect>, expected: [f64; 4]| {
            actual.is_some_and(|rect| {
                [
                    rect.origin.x,
                    rect.origin.y,
                    rect.size.width,
                    rect.size.height,
                ]
                .into_iter()
                .zip(expected)
                .all(|(value, expected)| value.is_finite() && (value - expected).abs() <= 0.01)
            })
        };
        near(info.scale_factor, self.scale, 0.000001)
            && near(info.content_scale, 1.0, 0.000001)
            && rect_matches(info.screen_rect, self.screen)
            && rect_matches(info.content_rect, self.content)
    }
}

impl DisplayFacts {
    fn backing_pixels(&self) -> Option<(u32, u32)> {
        let point_w = self.mode_points.0 as f64;
        let point_h = self.mode_points.1 as f64;
        if point_w <= 0.0 || point_h <= 0.0 {
            return None;
        }
        let scale_x = self.mode_pixels.0 as f64 / point_w;
        let scale_y = self.mode_pixels.1 as f64 / point_h;
        if !scale_x.is_finite()
            || !scale_y.is_finite()
            || scale_x <= 0.0
            || (scale_x - scale_y).abs() > 0.000001
        {
            return None;
        }
        let axis = |bounds_bits: u64| -> Option<u32> {
            let pixels = f64::from_bits(bounds_bits) * scale_x;
            if !pixels.is_finite()
                || pixels < 1.0
                || pixels > f64::from(u32::MAX)
                || (pixels - pixels.round()).abs() > 0.01
            {
                return None;
            }
            Some(pixels.round() as u32)
        };
        Some((axis(self.bounds[2])?, axis(self.bounds[3])?))
    }
}

fn live_facts(id: u32) -> Option<DisplayFacts> {
    let display = CGDisplay::new(id);
    if !display.is_online() || !display.is_active() {
        return None;
    }
    let mode = display.display_mode()?;
    let bounds = display.bounds();
    Some(DisplayFacts {
        identity: [
            display.serial_number(),
            display.vendor_number(),
            display.model_number(),
            display.unit_number(),
        ],
        mode_id: mode.mode_id(),
        mode_points: (mode.width(), mode.height()),
        mode_pixels: (mode.pixel_width(), mode.pixel_height()),
        live_pixels: (display.pixels_wide(), display.pixels_high()),
        bounds: [
            bounds.origin.x.to_bits(),
            bounds.origin.y.to_bits(),
            bounds.size.width.to_bits(),
            bounds.size.height.to_bits(),
        ],
        rotation: display.rotation().to_bits(),
        refresh_rate: mode.refresh_rate().to_bits(),
        pixel_encoding: mode.pixel_encoding().to_string(),
    })
}

/// Capture the native mode of the same SCDisplay that owns sourceRect.
pub(crate) struct RegionModeBracket {
    display_id: u32,
    facts: DisplayFacts,
}

impl RegionModeBracket {
    /// Resolve the opaque selected display against native active IDs before
    /// ScreenCaptureKit enumerates or caches a frame for this request.
    pub(crate) fn begin(monitor_id: &str) -> Option<Self> {
        core_graphics::display::CGDisplay::active_displays()
            .ok()?
            .into_iter()
            .find_map(|display_id| {
                if crate::macos_monitor_target::monitor_id_from_native_display_id(display_id)
                    .as_deref()
                    != Some(monitor_id)
                {
                    return None;
                }
                Some(Self {
                    display_id,
                    facts: live_facts(display_id)?,
                })
            })
    }

    pub(crate) fn finish(
        self,
        display_id: u32,
        frame: screencapturekit::cg::CGRect,
        parent_pixels: (u32, u32),
        source: crate::macos_region_plan::MacosLogicalSourceRect,
        output: (u32, u32),
    ) -> Option<RegionModeSnapshot> {
        let expected = [
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
        ];
        let bounds_match = expected
            .into_iter()
            .zip(self.facts.bounds)
            .all(|(sck, cg)| sck.is_finite() && (sck - f64::from_bits(cg)).abs() <= 0.01);
        if display_id != self.display_id
            || !bounds_match
            || self.facts.backing_pixels() != Some(parent_pixels)
            || live_facts(display_id).as_ref() != Some(&self.facts)
        {
            return None;
        }
        let frame_contract = FrameContract::new(&self.facts, frame, source, output)?;
        Some(RegionModeSnapshot {
            display_id,
            facts: self.facts,
            output,
            frame_contract,
        })
    }
}

#[derive(Clone)]
pub(crate) struct RegionModeSnapshot {
    display_id: u32,
    facts: DisplayFacts,
    output: (u32, u32),
    frame_contract: FrameContract,
}

impl RegionModeSnapshot {
    pub(crate) fn is_current(&self) -> bool {
        live_facts(self.display_id).as_ref() == Some(&self.facts)
    }

    /// The same exact source geometry can feed the recording's original
    /// picture size after an explicit Region choice at a paused cut.
    pub(crate) fn with_output_size(mut self, output: (u32, u32)) -> Self {
        self.output = output;
        self
    }
}

#[derive(Clone)]
pub(crate) struct RegionModeGuard {
    expected: RegionModeSnapshot,
    stop: Arc<AtomicBool>,
    writer: ScreenWriter,
    terminal: RegionTerminalSink,
    pause_gate: Option<crate::PauseGate>,
    failure: Arc<Mutex<FailureState>>,
}

#[derive(Default)]
struct FailureState {
    failed: bool,
    display_mode_failed: bool,
    input_cut_ms: Option<u64>,
}

impl RegionModeGuard {
    pub(crate) fn new(
        expected: RegionModeSnapshot,
        stop: Arc<AtomicBool>,
        writer: ScreenWriter,
        terminal: RegionTerminalSink,
    ) -> Self {
        Self {
            expected,
            stop,
            writer,
            terminal,
            pause_gate: None,
            failure: Arc::new(Mutex::new(FailureState::default())),
        }
    }

    pub(crate) fn with_pause_gate(mut self, gate: Option<crate::PauseGate>) -> Self {
        self.pause_gate = gate;
        self
    }

    pub(crate) fn failure_input_cut_ms(&self) -> Option<u64> {
        self.failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .input_cut_ms
    }

    pub(crate) fn display_mode_failed(&self) -> bool {
        self.failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .display_mode_failed
    }

    pub(crate) fn prestart_current(&self) -> bool {
        self.expected.is_current()
    }

    /// Called before each frame can enter the encoder or preview, and from the
    /// capture owner's 20 ms loop when SCK stops delivering frames. No new SCK
    /// session or permission prompt is needed for this CoreGraphics read.
    pub(crate) fn check(&self, sample: Option<&CMSampleBuffer>) -> bool {
        let mut failure = self
            .failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if failure.failed {
            return false;
        }
        let output_matches = sample
            .and_then(|sample| sample.image_buffer())
            .is_none_or(|buffer| {
                (
                    u32::try_from(buffer.width()),
                    u32::try_from(buffer.height()),
                ) == (Ok(self.expected.output.0), Ok(self.expected.output.1))
            });
        let frame_matches = sample.is_none_or(|sample| {
            sample.image_buffer().is_none() || self.expected.frame_contract.matches(sample)
        });
        let terminal_failure = self.terminal.has_failure();
        let display_current = self.expected.is_current();
        if display_current && output_matches && frame_matches && !terminal_failure {
            return true;
        }
        // A bad frame during a privately probed Resume cannot own Stop.
        // The native capture worker reports the Resume refusal instead.
        if self
            .pause_gate
            .as_ref()
            .is_some_and(crate::PauseGate::is_paused)
        {
            return false;
        }
        failure.input_cut_ms = Some(self.writer.latest_admitted_ms().unwrap_or(0));
        self.writer.request_stop();
        failure.display_mode_failed = !self.stop.load(Ordering::Acquire) && !terminal_failure;
        if failure.display_mode_failed {
            self.terminal.record_display_changed();
        }
        self.stop.store(true, Ordering::Release);
        failure.failed = true;
        false
    }
}
