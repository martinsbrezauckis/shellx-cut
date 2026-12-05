//! Ordinary direct PipeWire segments, including a serial-bound Region.
use crate::checkpoint::Checkpoints;
use crate::cursor_correlation;
use crate::linux_portal_capture::CapturePortal;
use crate::linux_runtime::cap_err;
use crate::{CaptureConfig, Result};
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

pub(super) struct Request<'a> {
    pub portal: &'a CapturePortal,
    pub cfg: &'a CaptureConfig,
    pub remote: OwnedFd,
    pub start: Instant,
    pub stop: Arc<AtomicBool>,
    pub dur: u64,
    pub raw: String,
    pub ffmpeg: String,
}

pub(super) async fn record(
    request: Request<'_>,
    checkpoints: &mut Option<Checkpoints>,
) -> Result<(u64, Option<cursor_correlation::PipewireCursorCapture>)> {
    let Request {
        portal,
        cfg,
        remote,
        start,
        stop,
        dur,
        raw: raw_for_async,
        ffmpeg: ff_for_async,
    } = request;
    let active_preview = cfg.active_preview.clone();
    let mut pw_fd = Some(remote);
    let mut segment_start_ms = 0u64;
    let mut meta_cursor: Option<cursor_correlation::PipewireCursorCapture> = None;
    let duration_ms = loop {
        let segment = checkpoints
            .as_mut()
            .map(|owner| owner.begin(segment_start_ms))
            .transpose()?;
        let segment_path = segment
            .as_ref()
            .map(|(_, path)| path.display().to_string())
            .unwrap_or_else(|| raw_for_async.clone());
        let interval_end = checkpoints
            .as_ref()
            .map(|owner| segment_start_ms.saturating_add(owner.interval_ms()))
            .unwrap_or(dur)
            .min(dur);
        let segment_preview = active_preview.as_ref().and_then(|preview| {
            preview
                .begin_segment()
                .map(|generation| (preview.clone(), generation))
        });
        let (capture_start_ms, ended_ms) = {
            let fd = pw_fd
                .take()
                .expect("every capture segment owns one portal PipeWire remote");
            let ff = ff_for_async.clone();
            let start_c = start;
            let stop_c = stop.clone();
            let readiness = cfg.readiness.clone();
            let node = portal.node;
            let clock = cfg.clock.clone().unwrap_or_default();
            let region = cfg.region;
            let region_validity = portal.region_validity();
            let source_serial = portal.source_serial();
            let cur = tokio::task::spawn_blocking(move || {
                crate::wayland_pw::capture(crate::wayland_pw::PipewireCaptureRequest {
                    pw_fd: Some(fd),
                    node,
                    dur_ms: interval_end,
                    start: start_c,
                    stop: stop_c,
                    raw_path: segment_path,
                    ff_bin: ff,
                    output_canvas: None,
                    window_content_size: None,
                    readiness,
                    active_preview: segment_preview,
                    clock,
                    region,
                    region_validity,
                    source_serial,
                    pause: None,
                })
            })
            .await
            .map_err(|e| cap_err("wayland_pw join", e))?
            .map_err(|e| cap_err("wayland_pw capture", e))?;
            if let Some(reason) = cur.stopped_reason {
                crate::capture_notes::publish(std::path::Path::new(&cfg.out_dir), &[reason]);
            }
            let cur = cur.captured;
            let cur_start_ms = cur.capture_start_ms;
            let cur_end_ms = cur.capture_end_ms;
            match meta_cursor.as_mut() {
                Some(accumulated)
                    if accumulated.frame_width == cur.frame_width
                        && accumulated.frame_height == cur.frame_height =>
                {
                    accumulated.metadata.extend(cur.metadata);
                    accumulated.invalidations.extend(cur.invalidations);
                    accumulated.segments.extend(cur.segments);
                    accumulated.capture_start_ms =
                        accumulated.capture_start_ms.min(cur.capture_start_ms);
                    accumulated.capture_end_ms = accumulated.capture_end_ms.max(cur.capture_end_ms);
                }
                Some(_) => {
                    return Err(cap_err(
                        "rotate PipeWire checkpoint",
                        "captured frame dimensions changed across checkpoints",
                    ));
                }
                None => meta_cursor = Some(cur),
            }
            (cur_start_ms, cur_end_ms)
        };
        if let Some(preview) = active_preview.as_ref() {
            preview.clear_current_generation();
        }
        if let (Some(owner), Some((sequence, staging))) = (checkpoints.as_mut(), segment) {
            owner.publish(
                sequence,
                &staging,
                record_recovery::CheckpointFacts {
                    start_ms: capture_start_ms,
                    end_ms: ended_ms,
                    event_offset_ms: capture_start_ms,
                    // External sidecars remain on this global clock; their
                    // first packet is not available in this backend, so do
                    // not publish a guessed zero offset.
                    audio_offset_ms: None,
                },
            )?;
        }
        if stop.load(Ordering::Relaxed) || ended_ms >= dur {
            break ended_ms;
        }
        // A PipeWire remote belongs to one encoder/consumer connection.
        // Reopen it for every checkpoint regardless of consumer, so a
        // Reopen after termination so no stale fd survives to the next segment.
        match portal.reopen_remote(&stop).await {
            Ok(fd) => pw_fd = Some(fd),
            Err(_) if cfg.region.is_some() && ended_ms > 0 => {
                let reason =
                    "The shared display could not continue. The cropped part was saved.".into();
                crate::capture_notes::publish(std::path::Path::new(&cfg.out_dir), &[reason]);
                cfg.clock
                    .clone()
                    .unwrap_or_default()
                    .stop_capture_at(&stop, Instant::now());
                break ended_ms;
            }
            Err(error) => return Err(error),
        }
        // Start the next encoder after portal reopen and segment verification.
        // Measure its wall-clock start so stitching preserves that gap.
        segment_start_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    };
    Ok((duration_ms, meta_cursor))
}
