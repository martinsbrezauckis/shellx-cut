//! Fresh consumers share portal consent but never replay a paused readiness image.

use super::pause::{Command, SegmentGate, WaylandPause};
use super::wayland::Request;
use crate::linux_portal_capture::CapturePortal;
use crate::linux_runtime::cap_err;
use crate::wayland_pw::PipewireCaptureOutput;
use crate::{CaptureRegion, PauseGate, ResumeScreenSelection, SessionPhase, StreamBoundaryKind};
use record_core::Result;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

pub(super) fn spawn(
    request: &Request<'_>,
    portal: &CapturePortal,
    region: Option<CaptureRegion>,
    fd: OwnedFd,
    path: PathBuf,
    gate: SegmentGate,
    output_canvas: Option<(u32, u32)>,
) -> tokio::task::JoinHandle<std::result::Result<PipewireCaptureOutput, String>> {
    let preview = request.cfg.active_preview.as_ref().and_then(|preview| {
        preview
            .begin_segment()
            .map(|generation| (preview.clone(), generation))
    });
    let capture = crate::wayland_pw::PipewireCaptureRequest {
        pw_fd: Some(fd),
        node: portal.node,
        dur_ms: gate.deadline_ms(),
        start: request.start,
        stop: request.stop.clone(),
        raw_path: path.display().to_string(),
        ff_bin: request.ffmpeg.clone(),
        output_canvas,
        window_content_size: (output_canvas.is_some() && portal.window_source)
            .then_some((portal.width, portal.height)),
        readiness: request.cfg.readiness.clone(),
        active_preview: preview,
        clock: request.cfg.clock.clone().unwrap_or_default(),
        region,
        region_validity: portal.region_validity(),
        source_serial: portal.source_serial(),
        pause: Some(gate),
    };
    tokio::task::spawn_blocking(move || crate::wayland_pw::capture(capture))
}

/// Region never reconnects after the portal revokes the reviewed display.
fn check_region_source(portal: &CapturePortal) -> Result<()> {
    if portal
        .region_validity()
        .is_some_and(|validity| !validity.is_live())
    {
        return Err(crate::linux_region::region_error(
            "The shared display disconnected.",
        ));
    }
    Ok(())
}

pub(super) async fn reopen(request: &Request<'_>, portal: &CapturePortal) -> Result<OwnedFd> {
    check_region_source(portal)?;
    let fd = tokio::time::timeout(Duration::from_secs(5), portal.reopen_remote(&request.stop))
        .await
        .map_err(|_| {
            cap_err(
                "resume screen sharing",
                "Opening the shared display took too long.",
            )
        })??;
    check_region_source(portal)?;
    Ok(fd)
}

pub(super) async fn reopen_if_running(
    request: &Request<'_>,
    portal: &CapturePortal,
) -> Result<Option<OwnedFd>> {
    match reopen(request, portal).await {
        Err(_) if request.stop.load(Ordering::Acquire) => Ok(None),
        result => result.map(Some),
    }
}

pub(super) struct PreparedResume {
    pub fd: OwnedFd,
    pub command: Command,
    pub stage: record_recovery::PrivateStaging,
    pub portal: Option<CapturePortal>,
    pub region: Option<CaptureRegion>,
    pub source_epoch: Option<u64>,
}

struct PortalConsent<'a>(&'a PauseGate, u64, bool);

impl<'a> PortalConsent<'a> {
    fn begin(gate: &'a PauseGate, generation: u64) -> Option<Self> {
        gate.begin_portal_consent(generation)
            .then(|| Self(gate, generation, false))
    }

    fn approve(&mut self) {
        self.2 = true;
    }
}

impl Drop for PortalConsent<'_> {
    fn drop(&mut self) {
        self.0.end_portal_consent(self.1, self.2);
    }
}

fn resume_is_current(control: &WaylandPause, generation: u64) -> bool {
    control.command().is_some_and(|command| {
        command.kind == StreamBoundaryKind::Resume && command.generation == generation
    }) && control.gate.phase() == SessionPhase::Resuming
        && !control.gate.is_terminal()
        && control
            .gate
            .resume_activation_status()
            .is_some_and(|status| status.generation == generation && status.failure.is_none())
}

/// Keep the paused checkpoint open if the exact source cannot be reopened.
pub(super) async fn prepare_resume(
    request: &Request<'_>,
    current_portal: &CapturePortal,
    current_region: Option<CaptureRegion>,
    control: &WaylandPause,
    attempted_generation: &mut u64,
    retired_reason: Option<&str>,
    mut service_camera: impl FnMut(),
) -> Option<PreparedResume> {
    while !request.stop.load(Ordering::Acquire) && !control.gate.screen_is_retired() {
        service_camera();
        let Some(command) = control.command().filter(|command| {
            command.kind == StreamBoundaryKind::Resume && command.generation > *attempted_generation
        }) else {
            tokio::time::sleep(Duration::from_millis(10)).await;
            continue;
        };
        *attempted_generation = command.generation;
        if !resume_is_current(control, command.generation) {
            continue;
        }
        let selection = request
            .cfg
            .clock
            .as_ref()
            .and_then(|clock| clock.resume_selection(command.generation));
        let switching = selection
            .as_ref()
            .is_some_and(|selection| !matches!(&selection.screen, ResumeScreenSelection::Keep));
        if let Some(reason) = retired_reason.filter(|_| !switching) {
            control.refuse_resume_with_reason(command.generation, reason);
            continue;
        }
        let stage = match record_recovery::PrivateStaging::create(
            Path::new(&request.cfg.out_dir),
            "wayland-resume",
            "segment.mp4",
        ) {
            Ok(stage) => stage,
            Err(_) => {
                control.refuse_resume_with_reason(command.generation, "the resumed screen writer could not be created. Check the recording folder and try again");
                continue;
            }
        };
        let candidate = match selection.as_ref().map(|selection| &selection.screen) {
            Some(ResumeScreenSelection::LinuxPortal(grant)) => {
                let Some(mut grant) = grant.take() else {
                    control.refuse_resume_with_reason(
                        command.generation,
                        "The selected shared source has already been used. Choose it again.",
                    );
                    continue;
                };
                match grant.take_portal() {
                    Some(portal) => Some((portal, None)),
                    None => {
                        control.refuse_resume_with_reason(
                            command.generation,
                            "The selected shared source closed. Choose it again.",
                        );
                        continue;
                    }
                }
            }
            Some(ResumeScreenSelection::LinuxRegion { region, grant }) => {
                let Some(grant) = grant.take() else {
                    control.refuse_resume_with_reason(
                        command.generation,
                        "The selected shared area has already been used. Choose the area again.",
                    );
                    continue;
                };
                match crate::linux_portal_capture::open(
                    Some(*region),
                    Some(grant),
                    &request.stop,
                    true,
                )
                .await
                {
                    Ok(portal) => Some((portal, Some(*region))),
                    Err(_) => {
                        control.refuse_resume_with_reason(
                            command.generation,
                            "The selected area could not be opened. Choose it again.",
                        );
                        continue;
                    }
                }
            }
            Some(ResumeScreenSelection::Keep) | None => None,
            Some(_) => {
                control.refuse_resume_with_reason(
                    command.generation,
                    "The chosen Linux source has no current portal grant. Choose it in the sharing picker while paused.",
                );
                continue;
            }
        };
        let (fd, portal, region, source_epoch) = match candidate {
            Some((mut portal, region)) => {
                let source_epoch = match request.cfg.source_lifecycle.as_ref() {
                    Some(lifecycle) => match lifecycle.prepare_replacement() {
                        Some(epoch) => Some(epoch),
                        None => {
                            portal.close().await;
                            control.refuse_resume_with_reason(
                                command.generation,
                                "The recording is ending. The new shared area cannot become active.",
                            );
                            continue;
                        }
                    },
                    None => None,
                };
                let fd = portal.take_remote().expect("admitted portal has a remote");
                (fd, Some(portal), region, source_epoch)
            }
            None => match reopen(request, current_portal).await {
                Ok(fd) => (fd, None, current_region, None),
                Err(_) if current_region.is_none() && !current_portal.window_source => {
                    // Some ScreenCast backends close a restored session when
                    // its first PipeWire consumer ends at Pause. A replacement
                    // must be reviewed in the picker; a cached token cannot
                    // silently select another monitor for the continued take.
                    let Some(mut consent) = PortalConsent::begin(&control.gate, command.generation)
                    else {
                        continue;
                    };
                    let chosen = crate::linux_portal_capture::choose_linux_resume_portal_source(
                        crate::linux_portal_capture::LinuxResumePortalKind::Display,
                        &request.stop,
                    )
                    .await;
                    if chosen.is_ok() {
                        consent.approve();
                    }
                    drop(consent);
                    let Ok(mut grant) = chosen else {
                        control.refuse_resume_with_reason(command.generation, "The selected display could not be reopened and a replacement was not shared. Choose another source or stop to save the recording.");
                        continue;
                    };
                    let Some(mut portal) = grant.take_portal() else {
                        control.refuse_resume_with_reason(command.generation, "The sharing picker did not grant a replacement display. Choose another source or stop to save the recording.");
                        continue;
                    };
                    let source_epoch = match request.cfg.source_lifecycle.as_ref() {
                        Some(lifecycle) => match lifecycle.prepare_replacement() {
                            Some(epoch) => Some(epoch),
                            None => {
                                portal.close().await;
                                control.refuse_resume_with_reason(command.generation, "The recording is ending. The shared display cannot become active.");
                                continue;
                            }
                        },
                        None => None,
                    };
                    let fd = portal.take_remote().expect("admitted portal has a remote");
                    (fd, Some(portal), None, source_epoch)
                }
                Err(_) => {
                    control.refuse_resume_with_reason(command.generation, "The selected display could not be reopened. Check the screen source and try again.");
                    continue;
                }
            },
        };
        // A portal chooser can outlive its original Resume or terminal Stop.
        // Never start a consumer for its stale grant or let it block the next
        // person's explicitly selected source.
        if request.stop.load(Ordering::Acquire) || !resume_is_current(control, command.generation) {
            if let Some(mut portal) = portal {
                portal.close().await;
            }
            continue;
        }
        return Some(PreparedResume {
            fd,
            command,
            stage,
            portal,
            region,
            source_epoch,
        });
    }
    None
}
