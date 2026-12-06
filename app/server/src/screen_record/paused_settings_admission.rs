//! Resolve the draft with ordinary Start authority before sending native Resume.
use super::paused_settings::{ResumePlan, SourceSelection};
use super::region_target::{ExactRegionRequest, RegionRect, RegionRequest, SelectionRequest};
use super::{capture_registry, monitor_start_admission, recording_controls};
use crate::state::AppState;
use cut_core::{error_codes, CutError};
use record_capture::{NativeResumeSelection, ResumeDeviceChange, ResumeScreenSelection};

pub(super) async fn current_project_control(
    state: &AppState,
    capture_id: &str,
) -> Result<super::capture_session_control::CaptureSessionControl, CutError> {
    super::recovery::validate_capture_id(capture_id)?;
    let (active, expected, control) = capture_registry::active_capture_snapshot()
        .filter(|(id, _, _)| id == capture_id)
        .ok_or_else(recording_controls::no_recording)?;
    debug_assert_eq!(active, capture_id);
    let current = state
        .project
        .read()
        .await
        .as_ref()
        .map(|store| store.dir.clone());
    if expected.is_none()
        || current
            .as_deref()
            .map(capture_registry::canonical_project_dir)
            != expected
    {
        return Err(unavailable("The open project does not own this recording."));
    }
    Ok(control)
}

pub(super) struct AdmissionFailure {
    pub(super) reason: &'static str,
    pub(super) screen_cause: Option<record_recovery::ScreenEndCause>,
}

impl AdmissionFailure {
    fn settings(reason: &'static str) -> Self {
        Self {
            reason,
            screen_cause: None,
        }
    }

    fn screen(reason: &'static str, cause: record_recovery::ScreenEndCause) -> Self {
        Self {
            reason,
            screen_cause: Some(cause),
        }
    }
}

pub(super) async fn admit(
    state: &AppState,
    capture_id: &str,
    control: &super::capture_session_control::CaptureSessionControl,
    plan: &mut ResumePlan,
    admission: super::capture_session_control::ResumeAdmission,
) -> Result<NativeResumeSelection, AdmissionFailure> {
    use record_recovery::ScreenEndCause;
    // Admission can spend a one-use Region ticket. Check all other settings
    // before acquiring or consuming the candidate screen.
    let camera = match plan.settings.camera.as_ref() {
        Some(camera) if !camera.enabled && admission.camera_retirement => ResumeDeviceChange::End,
        Some(camera) if !camera.enabled => {
            return Err(AdmissionFailure::settings(
                "The current camera cannot seal at this cut.",
            ));
        }
        change => {
            let device = change
                .and_then(|camera| camera.device_id.as_deref())
                .or(admission.camera_device.as_deref());
            if let Some(device) = device {
                super::camera_public::admit_selected(device).map_err(|_| {
                    AdmissionFailure::settings("The selected camera could not be opened.")
                })?;
                if Some(device) != admission.camera_device.as_deref() {
                    ResumeDeviceChange::Replace(device.to_owned())
                } else {
                    ResumeDeviceChange::Keep
                }
            } else {
                ResumeDeviceChange::Keep
            }
        }
    };
    let mut prepared_mic = None;
    let microphone = match plan.settings.microphone.as_ref() {
        Some(change) if !change.enabled => ResumeDeviceChange::End,
        change if change.is_some() || admission.microphone_enabled => {
            let token = change.and_then(|change| change.device.as_deref());
            let cached = admission
                .microphone_choice
                .as_ref()
                .filter(|(used, _)| token == Some(used.as_str()))
                .map(|(_, source)| source);
            let source = super::microphone::source_for_resume(
                cached.or(admission.microphone.as_ref()),
                token.filter(|_| cached.is_none()),
            )
            .await
            .map_err(|_| {
                AdmissionFailure::settings(
                    "The selected microphone is unavailable. Choose a microphone and try again.",
                )
            })?;
            if let Some(token) = token.filter(|_| cached.is_none()) {
                control.remember_microphone_choice(token, source.clone());
            }
            if !admission.microphone_selected
                || !control.microphone_input_open()
                || admission.microphone.as_ref() != Some(&source)
            {
                prepared_mic = Some(source);
            }
            ResumeDeviceChange::Keep
        }
        _ => ResumeDeviceChange::Keep,
    };
    let candidate = if plan.camera_only {
        None
    } else {
        plan.settings
            .source
            .as_ref()
            .or(admission.screen_source.as_ref())
    };
    if !plan.camera_only && record_capture::screen_capture_access_preflight() == Some(false) {
        return Err(AdmissionFailure::screen(
            "Screen recording permission is no longer available.",
            ScreenEndCause::ScreenRestartUnavailable,
        ));
    }
    let checked_screen = match candidate {
        None if plan.camera_only => ResumeScreenSelection::End,
        None => ResumeScreenSelection::Keep,
        #[cfg(target_os = "linux")]
        Some(SourceSelection::Portal { portal_kind }) => ResumeScreenSelection::LinuxPortal(
            control
                .take_paused_portal(plan.revision, *portal_kind)
                .map_err(|_| {
                    AdmissionFailure::screen(
                        "The shared screen selection is no longer available. Choose it again.",
                        ScreenEndCause::ScreenRestartUnavailable,
                    )
                })?,
        ),
        #[cfg(not(target_os = "linux"))]
        Some(SourceSelection::Portal { .. }) => {
            let _ = control;
            return Err(AdmissionFailure::screen(
                "Choose a display or window in this system's source picker.",
                ScreenEndCause::ScreenRestartUnavailable,
            ));
        }
        Some(SourceSelection::Display { monitor_id }) => {
            let monitors = super::doctor_projection::monitors(
                record_capture::list_monitors_checked().map_err(|_| {
                    AdmissionFailure::screen(
                        "Displays could not be checked. Try choosing the display again.",
                        ScreenEndCause::ScreenRestartUnavailable,
                    )
                })?,
            );
            monitor_start_admission::admit(None, Some(monitor_id), false, &monitors).map_err(
                |_| {
                    AdmissionFailure::screen(
                        "The selected display is no longer available.",
                        ScreenEndCause::DisplayUnavailable,
                    )
                },
            )?;
            ResumeScreenSelection::Display {
                monitor_id: monitor_id.clone(),
            }
        }
        Some(SourceSelection::Window { window }) => {
            let windows = super::doctor_projection::windows(record_capture::list_windows());
            monitor_start_admission::admit_window(
                Some(window),
                cfg!(any(windows, target_os = "macos")),
                &windows,
            )
            .map_err(|_| {
                let outcome = control.source_lifecycle_status();
                let cause = if plan.settings.source.is_none()
                    && outcome.state == record_capture::CaptureSourceLifecycleState::SourceLost
                {
                    ScreenEndCause::WindowClosed
                } else {
                    ScreenEndCause::ScreenRestartUnavailable
                };
                AdmissionFailure::screen(
                    "The selected window closed or is no longer available.",
                    cause,
                )
            })?;
            plan.confirmed_window_title = super::doctor_projection::window_title(&windows, window);
            ResumeScreenSelection::Window {
                window_id: window.clone(),
            }
        }
        Some(selection) => admit_region(state, capture_id, selection)
            .await
            .map_err(|_| {
                AdmissionFailure::screen(
                    "The selected area could not be opened. Choose the area again.",
                    ScreenEndCause::ScreenRestartUnavailable,
                )
            })?,
    };
    let screen = if plan.settings.source.is_none() && !plan.camera_only {
        ResumeScreenSelection::Keep
    } else {
        checked_screen
    };
    if matches!(microphone, ResumeDeviceChange::End) {
        control.seal_late_microphone_at_cut().map_err(|_| {
            AdmissionFailure::settings("The microphone could not turn off at the cut.")
        })?;
    }
    if let Some(source) = prepared_mic {
        control.prepare_late_microphone(&source).map_err(|_| {
            AdmissionFailure::settings("The selected microphone could not be opened.")
        })?;
        control.remember_admitted_microphone(source);
    }
    if plan.settings.system_audio == Some(true) && !admission.system_audio {
        control
            .prepare_late_system_audio()
            .map_err(|_| AdmissionFailure::settings("System sound could not start."))?;
    }
    Ok(NativeResumeSelection {
        screen,
        camera,
        microphone,
        system_audio: plan.settings.system_audio,
        settings_cut: None,
    })
}

async fn admit_region(
    state: &AppState,
    capture_id: &str,
    selection: &SourceSelection,
) -> Result<ResumeScreenSelection, CutError> {
    use super::region_start_admission as region;
    region::refuse_while_picker_open()?;
    let request = match selection {
        SourceSelection::Region { selection_id } => RegionRequest::Selection(SelectionRequest {
            selection_id: selection_id.clone(),
        }),
        SourceSelection::RegionExact {
            monitor_id,
            geometry_id,
            rect,
            ..
        } => RegionRequest::Exact(ExactRegionRequest {
            monitor_id: monitor_id.clone(),
            geometry_id: geometry_id.clone(),
            rect: RegionRect {
                left: rect.left,
                top: rect.top,
                width: rect.width,
                height: rect.height,
            },
        }),
        _ => return Err(super::region_target::invalid_region()),
    };
    region::validate_selectors(Some(&request), false)?;
    #[cfg(target_os = "linux")]
    {
        use super::source_preview;
        let SourceSelection::RegionExact {
            preview_generation: Some(generation),
            preview_lease_nonce: Some(nonce),
            ..
        } = selection
        else {
            return Err(region::live_region_required());
        };
        let RegionRequest::Exact(exact) = &request else {
            return Err(region::live_region_required());
        };
        let admitted = region::preview_target_from_request(
            state,
            &request,
            super::region_geometry_source::fresh_displays,
        )
        .await?;
        let grant = source_preview::take_paused_region_grant(
            capture_id,
            *generation,
            nonce,
            &exact.monitor_id,
            &exact.geometry_id,
            admitted.crop,
        )?;
        Ok(ResumeScreenSelection::LinuxRegion {
            region: admitted.crop,
            grant: record_capture::ResumePortalRegion::new(grant),
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = capture_id;
        let prepared = region::prepare_request(request)?;
        let admitted = region::admit_prepared_with_native(
            state,
            prepared,
            super::region_geometry_source::fresh_displays,
            region::native_selection_is_current,
        )
        .await?;
        Ok(ResumeScreenSelection::Region {
            monitor_id: admitted.monitor_id,
            region: admitted.crop,
        })
    }
}

pub(super) fn unavailable(reason: &str) -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "Cut could not use these paused recording settings.",
        reason,
    )
    .with_suggested_action("Choose another recording source while paused, or Stop and save.")
}
