//! Pause-aware segment ownership; one portal session survives every pause.

use super::pause::{millis, Command, SegmentGate, WaylandPause};
use crate::checkpoint::Checkpoints;
use crate::cursor_correlation::PipewireCursorCapture;
use crate::linux_portal_capture::CapturePortal;
use crate::linux_runtime::cap_err;
use crate::wayland_pw::PipewireCaptureOutput;
use crate::{CaptureConfig, StreamBoundaryKind};
use record_core::Result;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) struct Request<'a> {
    pub portal: &'a CapturePortal,
    pub first_remote: Option<OwnedFd>,
    pub cfg: &'a CaptureConfig,
    pub start: Instant,
    pub stop: Arc<AtomicBool>,
    pub limit_ms: u64,
    pub ffmpeg: String,
}

pub(super) struct StopOnExit(pub Arc<AtomicBool>, pub crate::CaptureClock);
impl Drop for StopOnExit {
    fn drop(&mut self) {
        self.1.stop_capture_at(&self.0, Instant::now());
    }
}

struct Shutdown {
    control: WaylandPause,
    stop: Arc<AtomicBool>,
}
impl Drop for Shutdown {
    fn drop(&mut self) {
        self.control
            .gate
            .closer()
            .close_terminal_and_stop_at(&self.stop, Instant::now());
        self.control.finish();
    }
}

pub(super) async fn record(
    mut request: Request<'_>,
    owner: &mut Checkpoints,
    control: WaylandPause,
) -> Result<(u64, Option<PipewireCursorCapture>)> {
    let _shutdown = Shutdown {
        control: control.clone(),
        stop: request.stop.clone(),
    };
    let clock = request
        .cfg
        .clock
        .clone()
        .unwrap_or_default()
        .with_resume_activation_stream(crate::RecordingStream::ScreenVideo);
    let mut remote = request.first_remote.take();
    let mut cursor = None;
    let mut segment_start_ms: u64 = 0;
    let mut last_end_ms = 0;
    let mut resumed = None;
    let mut attempted_generation = 0;
    let mut prepared_next = None;
    let mut retired_region = None;
    let mut active_portal: Option<CapturePortal> = None;
    let mut active_region = request.cfg.region;
    let mut pending_portal: Option<CapturePortal> = None;
    let mut pending_region = active_region;
    let mut pending_source_epoch = None;
    let mut source_switched = false;
    let mut output_canvas = active_region.map(|region| {
        let (_, _, width, height, _, _) = region.native_parts();
        (width, height)
    });
    loop {
        if request.stop.load(Ordering::Acquire) {
            // Preserve a Stop between remote reopen and checkpoint reservation.
            super::tail::seal_late_boundary(
                owner,
                &control,
                request.start,
                request.limit_ms,
                &mut last_end_ms,
                &mut cursor,
            )?;
            break;
        }
        let full_end = request
            .limit_ms
            .saturating_add(owner.pause_spans().total_paused_ms());
        let interval_end = segment_start_ms
            .saturating_add(owner.interval_ms())
            .min(full_end);
        let mut segment = if resumed.is_none() {
            Some(owner.begin(last_end_ms)?)
        } else {
            None
        };
        // Prepare privately while paused; reserve only after every stream is ready.
        let prepared: Option<record_recovery::PrivateStaging> = prepared_next.take();
        let path = prepared
            .as_ref()
            .map(|stage| stage.path())
            .or_else(|| segment.as_ref().map(|(_, path)| path.as_path()))
            .expect("one screen stage")
            .to_path_buf();
        let gate = SegmentGate::new(
            control.clone(),
            resumed.map(|command: Command| command.generation),
            if resumed.is_some() {
                u64::MAX / 4
            } else {
                interval_end
            },
        )
        .with_resume_limit(
            request
                .limit_ms
                .saturating_sub(owner.pause_spans().compact(last_end_ms))
                .min(owner.interval_ms()),
        );
        let probing = resumed.is_some();
        let fd = remote.take().expect("one fresh remote per screen consumer");
        let portal = pending_portal
            .as_ref()
            .or(active_portal.as_ref())
            .unwrap_or(request.portal);
        let region = if probing {
            pending_region
        } else {
            active_region
        };
        // An unchanged Resume must retain its established encoder path. Only
        // a person-selected replacement needs fitting to the Start canvas.
        let fit_canvas = if pending_portal.is_some() || source_switched {
            output_canvas
        } else {
            None
        };
        let mut worker = super::consumer::spawn(
            &request,
            portal,
            region,
            fd,
            path.clone(),
            if probing {
                gate.clone().into_probe()
            } else {
                gate.clone()
            },
            fit_canvas,
        );
        let mut opened_at_ms = None;
        let mut commit_resume = |at| -> std::result::Result<(), String> {
            let at_ms = millis(request.start, at);
            segment = Some(
                owner
                    .resume_segment_with_settings(
                        at_ms,
                        false,
                        resumed
                            .and_then(|command| clock.resume_selection(command.generation))
                            .and_then(|selection| selection.settings_cut.clone()),
                    )
                    .map_err(|error| error.cause)?,
            );
            opened_at_ms = Some(at_ms);
            Ok(())
        };
        let mut result = loop {
            tokio::select! {
                result = &mut worker => break result.map_err(|_| cap_err("screen worker", "The screen worker ended unexpectedly."))?,
                _ = tokio::time::sleep(Duration::from_millis(5)), if probing => {
                    if resumed.is_some_and(|c| control.gate.screen_active_since().is_some_and(|at| at >= c.at)) {
                        gate.enable_writing(u64::MAX / 4);
                    }
                },
            }
        };
        let mut failed_activation = false;
        if result.is_err() && probing && !request.stop.load(Ordering::Acquire) {
            super::resume_failure::refuse(
                &control,
                &gate,
                &clock,
                gate.resume_generation.expect("resumed probe"),
                "the selected screen capture could not restart",
                &request.stop,
            )
            .await?;
            failed_activation = true;
        }
        if probing
            && gate.is_ready()
            && result.is_ok()
            && !request.stop.load(Ordering::Acquire)
            && control.gate.screen_active_since().is_some()
        {
            // The preflight kept no paused pixels. Open a private writer and
            // commit the journal only when it has accepted its first picture.
            if let Some((new_result, failed)) = super::resume_consumer::capture(
                &request,
                portal,
                super::resume_consumer::ResumePicture {
                    region,
                    canvas: fit_canvas,
                    source_epoch: pending_source_epoch,
                    path: &path,
                },
                &gate,
                &clock,
                &mut commit_resume,
            )
            .await?
            {
                result = new_result;
                failed_activation = failed;
            }
        }
        let stopped_before_commit = request.stop.load(Ordering::Acquire);
        if output_canvas.is_none() {
            if let Ok(output) = &result {
                let size = (output.captured.frame_width, output.captured.frame_height);
                if size.0 > 0 && size.1 > 0 {
                    output_canvas = Some(size);
                }
            }
        }
        if opened_at_ms.is_some() {
            resumed = None;
            if let Some(candidate) = pending_portal.take() {
                if let Some(mut retired) = active_portal.replace(candidate) {
                    retired.close().await;
                }
                active_region = pending_region;
                retired_region = None;
                source_switched = true;
            }
            control.await_closed_boundary(&request.stop).await?;
        } else if let Some(mut candidate) = pending_portal.take() {
            candidate.close().await;
        }
        if let Some(preview) = request.cfg.active_preview.as_ref() {
            preview.clear_current_generation();
        }
        if failed_activation && resumed.is_none() && gate.accepted_frames() == 0 {
            result = Ok(PipewireCaptureOutput {
                captured: super::publication::empty_capture(
                    &control,
                    request.start,
                    opened_at_ms.unwrap_or(last_end_ms),
                    request
                        .limit_ms
                        .saturating_add(owner.pause_spans().total_paused_ms()),
                ),
                stopped_reason: None,
            });
        }
        if let Some(command) = resumed.take() {
            // A provisional frame has no journal reservation after a failure.
            // Dropping the private stage preserves the earlier paused prefix.
            super::publication::finish_unopened_resume(
                &control,
                &gate,
                command.generation,
                stopped_before_commit,
            )?;
            if !request.stop.load(Ordering::Acquire) && control.gate.closed_at().is_some() {
                control.await_closed_boundary(&request.stop).await?;
            }
            if let Some(pause) = control
                .command()
                .filter(|command| command.kind == StreamBoundaryKind::Pause)
            {
                control.seal_pause(pause.generation);
            }
        } else {
            last_end_ms = super::publication::publish(
                super::publication::Sealed {
                    result: result.map(|output| {
                        if let Some(reason) = output.stopped_reason {
                            retired_region = Some(reason);
                        }
                        output.captured
                    }),
                    checkpoint: segment.take().expect("active screen checkpoint"),
                    path: &path,
                    prepared: prepared.is_some(),
                    stopped: request.stop.load(Ordering::Acquire),
                    prior_end_ms: last_end_ms,
                    origin: request.start,
                    limit_ms: request.limit_ms,
                },
                owner,
                &control,
                &mut cursor,
            )?;
        }
        drop(prepared);
        if owner.pause_spans().open_start_ms().is_none() {
            control.await_closed_boundary(&request.stop).await?;
        }
        let mut seal_boundary = || {
            super::tail::seal_late_boundary(
                owner,
                &control,
                request.start,
                request.limit_ms,
                &mut last_end_ms,
                &mut cursor,
            )
        };
        seal_boundary()?;
        if request.stop.load(Ordering::Acquire) {
            seal_boundary()?;
            break;
        }
        if owner.pause_spans().compact(last_end_ms) >= request.limit_ms {
            break;
        }
        if owner.pause_spans().open_start_ms().is_some() {
            let current_portal = active_portal.as_ref().unwrap_or(request.portal);
            let Some(prepared) = super::consumer::prepare_resume(
                &request,
                current_portal,
                active_region,
                &control,
                &mut attempted_generation,
                retired_region.as_deref(),
                || {
                    control.gate.service_camera_only_resume(|generation, at| {
                        let cut = clock
                            .resume_selection(generation)
                            .and_then(|selection| selection.settings_cut.clone());
                        owner
                            .resume_camera_segment(millis(request.start, at), generation, cut)
                            .map_err(|error| error.cause)
                    });
                },
            )
            .await
            else {
                if control.gate.screen_is_retired() {
                    while !request.stop.load(Ordering::Acquire) {
                        record_camera_only_edges(owner, &control, &clock, request.start)?;
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    record_camera_only_edges(owner, &control, &clock, request.start)?;
                    last_end_ms = millis(
                        request.start,
                        control.gate.closed_at().unwrap_or_else(Instant::now),
                    );
                }
                break;
            };
            remote = Some(prepared.fd);
            resumed = Some(prepared.command);
            prepared_next = Some(prepared.stage);
            pending_portal = prepared.portal;
            pending_region = prepared.region;
            pending_source_epoch = prepared.source_epoch;
        } else {
            if last_end_ms
                >= request
                    .limit_ms
                    .saturating_add(owner.pause_spans().total_paused_ms())
            {
                break;
            }
            let current_portal = active_portal.as_ref().unwrap_or(request.portal);
            remote = match super::consumer::reopen_if_running(&request, current_portal).await {
                Ok(remote) => remote,
                Err(_) if active_region.is_some() && last_end_ms > 0 => {
                    retired_region = Some(
                        "The shared display could not continue. The cropped part was saved.".into(),
                    );
                    break;
                }
                Err(error) => return Err(error),
            };
            if remote.is_none() {
                super::tail::seal_late_boundary(
                    owner,
                    &control,
                    request.start,
                    request.limit_ms,
                    &mut last_end_ms,
                    &mut cursor,
                )?;
                break;
            }
            segment_start_ms = millis(request.start, Instant::now());
        }
    }
    if let Some(mut portal) = active_portal {
        portal.close().await;
    }
    if let Some(reason) = retired_region {
        crate::capture_notes::publish(Path::new(&request.cfg.out_dir), &[reason]);
    }
    Ok(super::timeline::compact_output(
        last_end_ms,
        cursor,
        owner.pause_spans(),
        control.gate.logical_elapsed_ms_at(Instant::now()),
        control.gate.screen_is_retired(),
    ))
}

fn record_camera_only_edges(
    owner: &mut Checkpoints,
    control: &WaylandPause,
    clock: &crate::CaptureClock,
    start: Instant,
) -> Result<()> {
    for crate::pause_gate::CameraOnlyEdge::Pause(at) in control.gate.take_camera_only_edges() {
        owner.pause_start(millis(start, at))?;
    }
    control.gate.service_camera_only_resume(|generation, at| {
        let cut = clock
            .resume_selection(generation)
            .and_then(|selection| selection.settings_cut.clone());
        owner
            .resume_camera_segment(millis(start, at), generation, cut)
            .map_err(|error| error.cause)
    });
    Ok(())
}
