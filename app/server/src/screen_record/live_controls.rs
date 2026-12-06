//! Public live-recording controls kept outside the capture orchestration root.

use super::{pause_control, recording_scenes};
use crate::state::AppState;
use cut_core::{CutError, VerbResult};
use serde_json::Value;

pub(crate) async fn scene_activate(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    recording_scenes::screen_record_scene_activate(state, args).await
}

pub(crate) async fn scene_timer(state: &AppState, args: Value) -> Result<VerbResult, CutError> {
    recording_scenes::screen_record_scene_timer(state, args).await
}

pub(crate) async fn pause(args: Value) -> Result<VerbResult, CutError> {
    pause_control::pause(args).await
}

pub(crate) async fn resume_in_project(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    pause_control::resume(state, args).await
}

pub(crate) async fn configure_paused(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    use super::{paused_settings::ConfigurePausedArgs, paused_settings_admission};
    let request: ConfigurePausedArgs = crate::dispatch::parse_args(args)?;
    if let (Some(revision), Some(super::paused_settings::SourceSelection::Portal { portal_kind })) =
        (request.settings_revision, request.settings.source.as_ref())
    {
        let revision = choose_paused_portal(
            state,
            &request.capture_id,
            Some(revision),
            *portal_kind,
            request.settings,
        )
        .await?;
        return Ok(settings_staged(&request.capture_id, revision));
    }
    let _project_transition = state.project_transition.lock().await;
    let control =
        paused_settings_admission::current_project_control(state, &request.capture_id).await?;
    let revision = control.stage_recording_settings(request.settings_revision, request.settings)?;
    Ok(settings_staged(&request.capture_id, revision))
}

fn settings_staged(capture_id: &str, revision: u64) -> VerbResult {
    VerbResult::ok(serde_json::json!({
        "capture_id": capture_id, "state": "paused", "revision": revision,
    }))
}

async fn choose_paused_portal(
    state: &AppState,
    capture_id: &str,
    revision: Option<u64>,
    kind: super::paused_settings::PortalKind,
    settings: super::paused_settings::SettingsPatch,
) -> Result<u64, CutError> {
    use super::paused_settings_admission::unavailable;
    #[cfg(target_os = "linux")]
    {
        use super::{
            paused_settings::PortalKind, paused_settings_admission::current_project_control,
        };
        let revision = revision.ok_or_else(|| {
            unavailable(
                "The paused recording settings revision is required before opening the sharing dialog.",
            )
        })?;
        let (control, _claim) = {
            let _project_transition = state.project_transition.lock().await;
            super::region_start_admission::refuse_while_picker_open()?;
            let control = current_project_control(state, capture_id).await?;
            let claim = control.claim_paused_portal_picker(revision)?;
            (control, claim)
        };
        let selected = match kind {
            PortalKind::Display => record_capture::LinuxResumePortalKind::Display,
            PortalKind::Window => record_capture::LinuxResumePortalKind::Window,
        };
        let stop = control.stop_signal();
        let grant = record_capture::choose_linux_resume_portal_source(selected, &stop)
            .await
            .map_err(super::record_err)?;
        let _project_transition = state.project_transition.lock().await;
        let current = current_project_control(state, capture_id).await?;
        if !current.same_reservation(&control) {
            return Err(unavailable(
                "The recording changed while the sharing dialog was open.",
            ));
        }
        current.stage_portal_settings(revision, settings, kind, grant)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (state, capture_id, revision, kind, settings);
        Err(unavailable(
            "Linux screen sharing portal choices are unavailable on this system.",
        ))
    }
}
