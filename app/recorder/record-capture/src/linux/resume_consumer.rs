//! Restart the selected Wayland source after the shared Resume edge.

use super::activation::FirstFrame;
use super::pause::SegmentGate;
use super::wayland::Request;
use crate::linux_portal_capture::CapturePortal;
use crate::wayland_pw::PipewireCaptureOutput;
use crate::{CaptureClock, CaptureRegion};
use record_core::Result;
use std::path::Path;
use std::sync::atomic::Ordering;

pub(super) struct ResumePicture<'a> {
    pub region: Option<CaptureRegion>,
    pub canvas: Option<(u32, u32)>,
    pub source_epoch: Option<u64>,
    pub path: &'a Path,
}

/// `None` means physical Stop won during portal reopen. The caller retains its
/// probe result and uses the exact terminal edge already held by the gate.
pub(super) async fn capture(
    request: &Request<'_>,
    portal: &CapturePortal,
    picture: ResumePicture<'_>,
    gate: &SegmentGate,
    clock: &CaptureClock,
    commit_resume: &mut impl FnMut(u64, std::time::Instant) -> std::result::Result<bool, String>,
) -> Result<Option<(std::result::Result<PipewireCaptureOutput, String>, bool)>> {
    let generation = gate.resume_generation.expect("resumed consumer generation");
    let fd = match super::consumer::reopen_if_running(request, portal).await {
        Ok(Some(fd)) => fd,
        Ok(None) => return Ok(None),
        Err(_) => {
            let cause =
                "the selected display could not be reopened. Check the screen source and try again";
            super::resume_failure::refuse(
                &gate.control,
                gate,
                clock,
                generation,
                cause,
                &request.stop,
            )
            .await?;
            return Ok(Some((Err(cause.into()), true)));
        }
    };

    let mut worker = super::consumer::spawn(
        request,
        portal,
        picture.region,
        fd,
        picture.path.to_path_buf(),
        gate.clone(),
        picture.canvas,
    );
    let mut committed = false;
    let mut failed = false;
    let mut closed_by_stop = false;
    let result = loop {
        tokio::select! {
            result = &mut worker => break result.map_err(|_| "the screen worker ended".to_owned()).and_then(std::convert::identity),
            _ = tokio::time::sleep(std::time::Duration::from_millis(5)), if !committed && !failed && !closed_by_stop => {
                let verdict = super::activation::commit_first_frame(gate, clock, &mut *commit_resume);
                // The held first picture reaches the encoder and the preview
                // only after a durable, admitted Resume edge.
                super::activation::settle_first_picture(gate, &verdict);
                match verdict {
                    Ok(FirstFrame::Admitted) => {
                        if let Some((epoch, lifecycle)) = picture.source_epoch.zip(request.cfg.source_lifecycle.as_ref()) {
                            lifecycle.confirm_replacement(epoch, false);
                        }
                        gate.control.resumed(generation);
                        committed = true;
                    }
                    Ok(FirstFrame::Waiting) => {}
                    Ok(FirstFrame::ClosedByStop) => closed_by_stop = true,
                    Err(cause) => {
                        super::resume_failure::refuse(&gate.control, gate, clock, generation, &cause, &request.stop).await?;
                        failed = true;
                    }
                }
            }
        }
    };
    if !committed && !failed && !closed_by_stop && !request.stop.load(Ordering::Acquire) {
        let cause = "the shared screen supplied no usable picture";
        super::resume_failure::refuse(&gate.control, gate, clock, generation, cause, &request.stop)
            .await?;
        failed = true;
    }
    Ok(Some((result, failed)))
}
