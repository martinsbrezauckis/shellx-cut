//! One capture session with privately prepared, independently sealed writers.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use record_core::{error_codes, RecordError, Result, Settings};
use record_recovery::{PrivateStaging, PrivateStagingGuard, SharedPrivateStaging};

use crate::checkpoint::Checkpoints;
use crate::windows_checkpoint_worker::{BackgroundWindowsPublisher, RetiredPart, WriterStage};
use crate::windows_wgc_clock_origin::{FirstFramePlacement, QpcCaptureOrigin};
use crate::windows_wgc_encoder::WgcVideoEncoder;
use crate::windows_wgc_handler::LiveWgcControl;
use crate::windows_wgc_run::WgcNativeControl;
use crate::windows_wgc_timing::WgcTimingRecorder;
use crate::windows_writer_rotation::WriterSwap;
use crate::CaptureConfig;

// Field order keeps the native encoder closed before its private path drops.
struct PreparedWriter {
    encoder: WgcVideoEncoder,
    stage: PrivateStagingGuard,
    timing: WgcTimingRecorder,
}

struct ActiveWriter {
    stage: WriterStage,
    timing: WgcTimingRecorder,
    reserved_start_ms: u64,
}

mod activation;
pub(crate) mod microphone;
mod pause;
mod refresh;
mod rotation;

pub(crate) fn capture(
    cfg: &CaptureConfig,
    stop: &Arc<AtomicBool>,
    first_frame: &crate::windows_first_frame::WindowsFirstFrameAnchor,
    settings: &Settings,
    mut checkpoints: Checkpoints,
    mut start_control: impl FnMut(
        &Path,
        u64,
        bool,
        Option<&crate::ResumeScreenSelection>,
        Option<SharedPrivateStaging>,
    ) -> Result<(LiveWgcControl, WgcTimingRecorder)>,
) -> Result<(u64, Checkpoints, Vec<String>)> {
    let duration_ms = cfg.duration_ms.unwrap_or(u64::MAX / 4);
    let interval = checkpoints.interval_ms();
    let initial = checkpoints.begin_windows_wgc(0)?;
    let initial_stage = checkpoints.active_staging();
    let (publisher, initial_path) = BackgroundWindowsPublisher::start(
        checkpoints,
        initial,
        tool("SHELLX_RECORD_FFMPEG", "ffmpeg"),
        tool("SHELLX_RECORD_FFPROBE", "ffprobe"),
    )?;
    let (mut control, timing) = start_control(&initial_path, 0, false, None, initial_stage)?;
    let mut active = Some(ActiveWriter {
        stage: WriterStage::Journal,
        timing,
        reserved_start_ms: 0,
    });
    let mut prepared = None;
    let mut notes = Vec::new();
    let result = (|| {
        let Some((start, origin)) =
            first_frame.wait_started(stop, || publisher.failure().map_or(Ok(()), Err))?
        else {
            stop_capture(cfg, stop, Instant::now());
            let _ = control.close();
            return Err(error(
                "capture stopped before the first video frame arrived",
            ));
        };
        let mut pause = pause::PauseRoute::new(cfg, stop)?;
        let mut next_boundary_ms = interval;
        loop {
            if let Some(failure) = publisher.failure() {
                return Err(failure);
            }
            refuse_when_encoder_stalled()?;
            if let Some(pause) = &mut pause {
                pause.service(
                    cfg,
                    &mut control,
                    &publisher,
                    &mut active,
                    &mut prepared,
                    stop,
                    start,
                    origin,
                    settings,
                    &mut next_boundary_ms,
                    interval,
                    &mut start_control,
                    &mut notes,
                )?;
            }
            let paused_end = pause.as_ref().and_then(pause::PauseRoute::paused_end);
            if let Some(end_ms) = paused_end {
                if stop.load(Ordering::Acquire) {
                    if let Some(lifecycle) = cfg.source_lifecycle.as_ref() {
                        lifecycle.expect_terminal_close();
                    }
                    // A private Resume attempt cannot advance a paused journal.
                    let closed_source = control.source_closed.load(Ordering::Acquire);
                    let closed = control.close();
                    if !closed_source {
                        closed?;
                    }
                    active.take();
                    return Ok(
                        if pause
                            .as_ref()
                            .is_some_and(pause::PauseRoute::camera_only_committed)
                        {
                            elapsed_at(
                                start,
                                pause
                                    .as_ref()
                                    .and_then(pause::PauseRoute::stop_at)
                                    .unwrap_or_else(Instant::now),
                            )
                        } else {
                            end_ms
                        },
                    );
                }
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            if !stop.load(Ordering::Acquire)
                && pause.as_ref().is_some_and(pause::PauseRoute::gate_closed)
            {
                // The coordinator closes the gate before delivering its command.
                // Do not cross a part boundary in that small delivery interval.
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            let full_end = pause
                .as_ref()
                .map_or(duration_ms, |pause| pause.wall_limit(duration_ms));
            let end_at = next_boundary_ms.min(full_end);
            let current = active
                .as_mut()
                .ok_or_else(|| error("The active screen writer is missing."))?;
            if stop.load(Ordering::Acquire) || elapsed_ms(start) >= full_end {
                if let Some(lifecycle) = cfg.source_lifecycle.as_ref() {
                    lifecycle.expect_terminal_close();
                }
                let boundary_at = pause
                    .as_ref()
                    .and_then(pause::PauseRoute::stop_at)
                    .unwrap_or_else(Instant::now);
                stop_capture(cfg, stop, boundary_at);
                control.close_at(boundary_at)?;
                let end_ms = elapsed_at(start, boundary_at).max(current.reserved_start_ms);
                let end_ms = if current.timing.accepted_frames() == 0 {
                    end_ms
                } else {
                    end_ms.max(current.reserved_start_ms + 1)
                };
                let media_start_ms =
                    media_start(&current.timing, origin, current.reserved_start_ms)?;
                submit_terminal(
                    &publisher,
                    RetiredPart {
                        stage: std::mem::replace(&mut current.stage, WriterStage::Journal),
                        reserved_start_ms: current.reserved_start_ms,
                        media_start_ms,
                        end_ms,
                        boundary_at,
                        next_start_ms: None,
                        next_media_start: None,
                        timing: current.timing.clone(),
                        close_writer: Box::new(|| Ok(())),
                    },
                )?;
                return Ok(end_ms);
            }
            if elapsed_ms(start) < end_at {
                if end_at < full_end
                    && prepared.is_none()
                    && end_at.saturating_sub(elapsed_ms(start)) <= 1_000
                {
                    // Preparing a sink never owns the callback lock.
                    refuse_when_encoder_stalled()?;
                    prepared = Some(prepare_writer(cfg, settings, start, origin, 0)?);
                }
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            refuse_when_encoder_stalled()?;
            if rotation::rotate(
                &mut control,
                &publisher,
                current,
                &mut prepared,
                start,
                origin,
            )? {
                next_boundary_ms = next_boundary_ms.saturating_add(interval);
            }
        }
    })();
    if result.is_err() {
        stop_capture(cfg, stop, Instant::now());
        let _ = control.close();
    }
    let published = publisher.finish();
    result.and_then(|duration| {
        published.map(|checkpoints| {
            let gate = cfg.clock.as_ref().and_then(crate::CaptureClock::pause_gate);
            let shared_stop_ms = gate.map(|gate| gate.logical_elapsed_ms_at(Instant::now()));
            let compact_duration = match shared_stop_ms {
                Some(duration_ms) if gate.is_some_and(|gate| gate.screen_is_retired()) => {
                    duration_ms
                }
                _ => checkpoints.compact_screen_stop_ms(duration, shared_stop_ms),
            };
            (compact_duration, checkpoints, notes)
        })
    })
}

/// Exit early on an observed stall. The callback also checks under the
/// registry lock before swapping, and each previously admitted encoder has
/// its own reserved reaper even when a timeout races with preparation.
pub(crate) fn refuse_when_encoder_stalled() -> Result<()> {
    crate::admit_windows_screen_capture()
}

pub(crate) fn stop_capture(cfg: &CaptureConfig, stop: &AtomicBool, at: Instant) {
    cfg.clock
        .clone()
        .unwrap_or_default()
        .stop_capture_at(stop, at);
}

fn prepare_writer(
    cfg: &CaptureConfig,
    settings: &Settings,
    start: Instant,
    origin: QpcCaptureOrigin,
    reserved: u64,
) -> Result<PreparedWriter> {
    let stage = PrivateStagingGuard::new(
        PrivateStaging::create_windows_wgc(&PathBuf::from(&cfg.out_dir))
            .map_err(|cause| error(&cause.to_string()))?,
    );
    let stage_path = stage
        .path()
        .ok_or_else(|| error("private staging path missing"))?;
    let timing = WgcTimingRecorder::new(start, settings.fps as u32, &stage_path);
    let boundary = origin.reserved_boundary_hns(reserved).map_err(error)?;
    let encoder = WgcVideoEncoder::new_with_clock(
        settings.width,
        settings.height,
        settings.fps as u32,
        &stage_path,
        Some((start, origin, boundary)),
        Some(stage.share()),
    )
    .map_err(|cause| error(&cause.to_string()))?;
    Ok(PreparedWriter {
        encoder,
        stage,
        timing,
    })
}

fn submit(publisher: &BackgroundWindowsPublisher, part: RetiredPart) -> Result<()> {
    publisher.try_retire(part).map_err(|(failure, part)| {
        // Queue backpressure is a terminal capture failure, never permission
        // to discard a writer or silently omit its samples.
        let _ = (part.close_writer)();
        failure
    })
}

fn submit_terminal(publisher: &BackgroundWindowsPublisher, mut part: RetiredPart) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match publisher.try_retire(part) {
            Ok(()) => return Ok(()),
            Err((failure, returned)) => {
                if failure.cause == "Windows checkpoint writer queue is full"
                    && Instant::now() < deadline
                {
                    part = *returned;
                    thread::sleep(Duration::from_millis(5));
                } else {
                    let _ = (returned.close_writer)();
                    return Err(failure);
                }
            }
        }
    }
}

fn media_start(
    timing: &WgcTimingRecorder,
    origin: QpcCaptureOrigin,
    reserved: u64,
) -> Result<Option<u64>> {
    timing
        .first_accepted_native_timestamp_100ns()
        .map(|native| {
            origin
                .place_first_frame(native, reserved)
                .and_then(|placement| match placement {
                    FirstFramePlacement::AtOrAfterStart { start_ms } => Ok(start_ms),
                    FirstFramePlacement::BeforeStart { lead_hns }
                        if reserved == 0 || lead_hns < 10_000 =>
                    {
                        Ok(reserved)
                    }
                    FirstFramePlacement::BeforeStart { .. } => {
                        Err("first native frame predates the writer's fallback cut")
                    }
                })
                .map_err(error)
        })
        .transpose()
}

fn await_first_native(timing: &WgcTimingRecorder, timeout: Duration) -> Option<i64> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(native) = timing.first_accepted_native_timestamp_100ns() {
            return Some(native);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn elapsed_at(start: Instant, at: Instant) -> u64 {
    u64::try_from(at.saturating_duration_since(start).as_millis()).unwrap_or(u64::MAX)
}

fn elapsed_ms(start: Instant) -> u64 {
    elapsed_at(start, Instant::now())
}

fn tool(variable: &str, fallback: &str) -> String {
    std::env::var(variable).unwrap_or_else(|_| fallback.to_owned())
}

fn error(cause: &str) -> RecordError {
    RecordError::new(error_codes::CAPTURE, "rotate recording writer", cause).with_action(
        "Restore the selected screen or window, then resume; or stop to save the recorded parts.",
    )
}
