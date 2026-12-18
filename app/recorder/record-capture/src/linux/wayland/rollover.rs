//! Keep reading pictures while the owner verifies the previous checkpoint.
//! Only one consumer writes at a time. Its private file cannot be published
//! until the preceding part passes the normal full decode and journal append.

use super::{millis, Request, SegmentGate, WaylandPause};
use crate::checkpoint::Checkpoints;
use crate::cursor_correlation::PipewireCursorCapture;
use crate::linux::{consumer, publication};
use crate::linux_portal_capture::CapturePortal;
use crate::linux_runtime::cap_err;
use crate::wayland_pw::PipewireCaptureOutput;
use record_core::Result;
use record_recovery::PrivateStaging;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Instant;

pub(super) struct Closed {
    pub result: std::result::Result<PipewireCaptureOutput, String>,
    pub checkpoint: (u64, PathBuf),
    pub prepared: Option<PrivateStaging>,
    pub deadline_ms: u64,
    pub prior_end_ms: u64,
}

pub(super) struct Source<'a> {
    pub portal: &'a CapturePortal,
    pub region: Option<crate::CaptureRegion>,
    pub canvas: Option<(u32, u32)>,
}

struct Next {
    stage: PrivateStaging,
    deadline_ms: u64,
    worker: tokio::task::JoinHandle<std::result::Result<PipewireCaptureOutput, String>>,
}

async fn start_next(
    request: &Request<'_>,
    control: &WaylandPause,
    source: &Source<'_>,
    full_end: u64,
    interval: u64,
) -> Result<Option<Next>> {
    let Some(fd) = consumer::reopen_if_running(request, source.portal).await? else {
        return Ok(None);
    };
    let stage = PrivateStaging::create(
        Path::new(&request.cfg.out_dir),
        "wayland-roll",
        "segment.mp4",
    )
    .map_err(|error| cap_err("prepare screen checkpoint", error))?;
    let now = millis(request.start, Instant::now());
    if now >= full_end || control.gate.closed_at().is_some() || request.stop.load(Ordering::Acquire)
    {
        return Ok(None);
    }
    let deadline_ms = now.saturating_add(interval).min(full_end);
    let worker = consumer::spawn(
        request,
        source.portal,
        source.region,
        fd,
        stage.path().to_owned(),
        SegmentGate::new(control.clone(), None, deadline_ms),
        source.canvas,
    );
    Ok(Some(Next {
        stage,
        deadline_ms,
        worker,
    }))
}

pub(super) async fn publish(
    request: &Request<'_>,
    owner: &mut Checkpoints,
    control: &WaylandPause,
    cursor: &mut Option<PipewireCursorCapture>,
    source: Source<'_>,
    mut part: Closed,
) -> Result<(u64, Option<String>)> {
    let full_end = request
        .limit_ms
        .saturating_add(owner.pause_spans().total_paused_ms());
    loop {
        let path = part
            .prepared
            .as_ref()
            .map_or(part.checkpoint.1.as_path(), PrivateStaging::path);
        let mut reason = None;
        let result = part.result.map(|output| {
            reason = output.stopped_reason;
            output.captured
        });
        let stopped = request.stop.load(Ordering::Acquire);
        let next = if !stopped
            // A Region has a serial-bound grant with separate source-loss
            // handling. Leave its guarded reopen in the owner loop.
            && source.region.is_none()
            && reason.is_none()
            && control.gate.closed_at().is_none()
            && part.deadline_ms < full_end
            && result.as_ref().is_ok_and(|capture| {
                !capture.segments.is_empty() && capture.capture_end_ms == part.deadline_ms
            }) {
            start_next(request, control, &source, full_end, owner.interval_ms()).await
        } else {
            Ok(None)
        };
        let sealed = publication::Sealed {
            result,
            checkpoint: part.checkpoint.clone(),
            path,
            prepared: part.prepared.is_some(),
            stopped: request.stop.load(Ordering::Acquire),
            prior_end_ms: part.prior_end_ms,
            origin: request.start,
            limit_ms: request.limit_ms,
        };
        let Ok(Some(next)) = next else {
            // A failed reopen must never cost the already closed prefix.
            let end = publication::publish(sealed, owner, control, cursor)?;
            next?;
            return Ok((end, reason));
        };

        // A Pause or Stop during verification belongs to the new consumer.
        // Never extend this checkpoint or acknowledge that edge on its behalf.
        let reserved = publication::publish_rolling(sealed, owner, cursor)
            .and_then(|end| owner.begin(end).map(|checkpoint| (end, checkpoint)));
        drop(part.prepared);
        let (end, checkpoint) = match reserved {
            Ok(value) => value,
            Err(error) => {
                control
                    .gate
                    .closer()
                    .close_terminal_and_stop_at(&request.stop, Instant::now());
                let _ = next.worker.await;
                return Err(error);
            }
        };
        let result = next
            .worker
            .await
            .map_err(|_| cap_err("screen worker", "The screen worker ended unexpectedly."))?;
        if let Some(preview) = request.cfg.active_preview.as_ref() {
            preview.clear_current_generation();
        }
        control.await_closed_boundary(&request.stop).await?;
        part = Closed {
            result,
            checkpoint,
            prepared: Some(next.stage),
            deadline_ms: next.deadline_ms,
            prior_end_ms: end,
        };
    }
}
