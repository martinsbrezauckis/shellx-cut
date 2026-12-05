//! Screen-record dispatch adapters.
//!
//! Keeps the recorder-specific routes out of the top-level schema dispatcher.
//! The stop and polish adapters deliberately call the parent-private handlers:
//! those handlers coordinate existing dispatch sub-verbs, while low-level
//! recorder operations remain in `crate::screen_record`.

use super::{screen_record_polish, screen_record_stop};
use crate::registry::verb_contract::DispatchTarget;
use crate::state::AppState;
use cut_core::{Actor, CutError, VerbResult};
use serde_json::Value;

pub(super) fn validate_args(
    state: &AppState,
    spec: &crate::registry::VerbSpec,
    args: &Value,
) -> Result<(), CutError> {
    if spec.behavior.dispatch == DispatchTarget::ScreenRecordConfigurePaused
        && args
            .as_object()
            .is_some_and(|args| !args.contains_key("settings_revision"))
    {
        // Validate the rest of the advertised schema, then let the live take
        // refuse the original arguments with its actual settings revision.
        let mut shape = args.clone();
        shape["settings_revision"] = Value::from(0);
        return state.registry.validate_args(spec, &shape);
    }
    state.registry.validate_args(spec, args)
}

pub(super) async fn dispatch(
    target: DispatchTarget,
    state: &AppState,
    args: Value,
    actor: Actor,
) -> VerbResult {
    match target {
        DispatchTarget::ScreenRecordRenderCachePreview
        | DispatchTarget::ScreenRecordRenderCacheRemove => {
            crate::screen_record::render_cleanup::handle(
                state,
                args,
                matches!(target, DispatchTarget::ScreenRecordRenderCacheRemove),
                actor,
            )
            .await
            .into()
        }
        DispatchTarget::ScreenRecordCameraReset => {
            crate::screen_record::camera_look::reset(state, args, actor)
                .await
                .into()
        }
        DispatchTarget::ScreenRecordTakeLink => Err(crate::screen_record::take_edit::bad(
            "take_link is internal to polish",
            "this link is created only while a recording is polished",
            "Call screen_record.polish to create the editable recording link.",
        ))
        .into(),
        DispatchTarget::ScreenRecordMakeEditable => {
            crate::screen_record::make_editable::handle(state, args, actor)
                .await
                .into()
        }
        DispatchTarget::ScreenRecordTakeRefresh => {
            crate::screen_record::take_refresh_job::start(state, args, actor)
                .await
                .into()
        }
        DispatchTarget::ScreenRecordZoomList
        | DispatchTarget::ScreenRecordZoomSet
        | DispatchTarget::ScreenRecordZoomAdd
        | DispatchTarget::ScreenRecordZoomUpdate
        | DispatchTarget::ScreenRecordZoomRemove
        | DispatchTarget::ScreenRecordZoomAuto => {
            let verb = match target {
                DispatchTarget::ScreenRecordZoomList => "screen_record.zoom_list",
                DispatchTarget::ScreenRecordZoomSet => "screen_record.zoom_set",
                DispatchTarget::ScreenRecordZoomAdd => "screen_record.zoom_add",
                DispatchTarget::ScreenRecordZoomUpdate => "screen_record.zoom_update",
                DispatchTarget::ScreenRecordZoomRemove => "screen_record.zoom_remove",
                _ => "screen_record.zoom_auto",
            };
            crate::screen_record::take_edit::handle(state, verb, args, actor)
                .await
                .into()
        }
        DispatchTarget::ScreenRecordDoctor => doctor(args).await,
        DispatchTarget::ScreenRecordMicrophoneSelection => microphone_selection(args).await,
        DispatchTarget::ScreenRecordSystemAudioProbe => system_audio_probe(args).await,
        DispatchTarget::ScreenRecordRehearsalStart => rehearsal_start(args).await,
        DispatchTarget::ScreenRecordRehearsalDiscard => rehearsal_discard(args).await,
        DispatchTarget::ScreenRecordStart => start(state, args, actor).await,
        DispatchTarget::ScreenRecordSceneActivate => scene_activate(state, args).await,
        DispatchTarget::ScreenRecordSceneTimer => scene_timer(state, args).await,
        DispatchTarget::ScreenRecordConfigurePaused => {
            crate::screen_record::live_controls::configure_paused(state, args)
                .await
                .into()
        }
        DispatchTarget::ScreenRecordPause => pause(args).await,
        DispatchTarget::ScreenRecordResume => resume(state, args).await,
        DispatchTarget::ScreenRecordRecoveryStatus => recovery_status(state, args).await,
        DispatchTarget::ScreenRecordStatus => status(args).await,
        DispatchTarget::ScreenRecordActive => {
            crate::screen_record::active_capture::active_handler(args)
                .await
                .into()
        }
        DispatchTarget::ScreenRecordPending => {
            crate::screen_record::pending_recordings::pending_handler(args)
                .await
                .into()
        }
        DispatchTarget::ScreenRecordPendingDismiss => {
            crate::screen_record::pending_recordings::dismiss_handler(args)
                .await
                .into()
        }
        DispatchTarget::ScreenRecordRecover => {
            crate::screen_record::recover_take::recover_handler(state, args, actor)
                .await
                .into()
        }
        DispatchTarget::ScreenRecordLiveFrame => live_frame(args),
        DispatchTarget::ScreenRecordPreviewCapability => preview_capability(args),
        DispatchTarget::ScreenRecordPreviewStart => preview_start(state, args).await,
        DispatchTarget::ScreenRecordPreviewStatus => preview_status(state, args).await,
        DispatchTarget::ScreenRecordPreviewFrame => preview_frame(state, args).await,
        DispatchTarget::ScreenRecordPreviewPause => preview_pause(args),
        DispatchTarget::ScreenRecordPreviewResume => preview_resume(state, args).await,
        DispatchTarget::ScreenRecordPreviewHide => preview_hide(args),
        DispatchTarget::ScreenRecordPreviewStop => preview_stop(args),
        DispatchTarget::ScreenRecordStop => stop(state, args, actor).await,
        DispatchTarget::ScreenRecordStudioEvent => studio_event(state, args).await,
        DispatchTarget::ScreenRecordAutoedit => autoedit(state, args).await,
        DispatchTarget::ScreenRecordPolish => polish(state, args, actor).await,
        DispatchTarget::ScreenRecordExport => export(state, args).await,
        DispatchTarget::ScreenRecordCopyRaw => copy_raw(state, args).await,
        _ => unreachable!("top-level dispatcher admitted a non-recording target"),
    }
}

pub(super) async fn doctor(args: Value) -> VerbResult {
    crate::screen_record::screen_record_doctor(args)
        .await
        .into()
}

pub(super) async fn microphone_selection(args: Value) -> VerbResult {
    crate::screen_record::microphone::selection_handler(args)
        .await
        .into()
}

pub(super) async fn system_audio_probe(args: Value) -> VerbResult {
    crate::screen_record::system_audio_capture::probe_handler(args)
        .await
        .into()
}

pub(super) async fn rehearsal_start(args: Value) -> VerbResult {
    crate::screen_record::rehearsal::start(args).await.into()
}

pub(super) async fn rehearsal_discard(args: Value) -> VerbResult {
    crate::screen_record::rehearsal::discard(args).into()
}

pub(super) async fn start(state: &AppState, args: Value, actor: Actor) -> VerbResult {
    crate::screen_record::screen_record_start_with_actor(state, args, actor)
        .await
        .into()
}

pub(super) async fn scene_activate(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::live_controls::scene_activate(state, args)
        .await
        .into()
}

pub(super) async fn scene_timer(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::live_controls::scene_timer(state, args)
        .await
        .into()
}

pub(super) async fn pause(args: Value) -> VerbResult {
    crate::screen_record::live_controls::pause(args)
        .await
        .into()
}

pub(super) async fn resume(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::live_controls::resume_in_project(state, args)
        .await
        .into()
}

pub(super) async fn recovery_status(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::recovery_status_handler(state, args)
        .await
        .into()
}

pub(super) async fn status(args: Value) -> VerbResult {
    crate::screen_record::readiness_status_handler(args)
        .await
        .into()
}

pub(super) fn live_frame(args: Value) -> VerbResult {
    crate::screen_record::live_frame_handler(args).into()
}

pub(super) fn preview_capability(args: Value) -> VerbResult {
    crate::screen_record::source_preview_capability_handler(args).into()
}

pub(super) async fn preview_start(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::source_preview_start_handler(state, args)
        .await
        .into()
}

pub(super) async fn preview_status(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::source_preview_status_handler(state, args)
        .await
        .into()
}

pub(super) async fn preview_frame(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::source_preview_frame_handler(state, args)
        .await
        .into()
}

pub(super) fn preview_pause(args: Value) -> VerbResult {
    crate::screen_record::source_preview_pause_handler(args).into()
}

pub(super) async fn preview_resume(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::source_preview_resume_handler(state, args)
        .await
        .into()
}

pub(super) fn preview_hide(args: Value) -> VerbResult {
    crate::screen_record::source_preview_hide_handler(args).into()
}

pub(super) fn preview_stop(args: Value) -> VerbResult {
    crate::screen_record::source_preview_stop_handler(args).into()
}

pub(super) async fn stop(state: &AppState, args: Value, actor: Actor) -> VerbResult {
    screen_record_stop(state, args, actor).await.into()
}

pub(super) async fn studio_event(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record_studio::screen_record_studio_event(state, args)
        .await
        .into()
}

pub(super) async fn autoedit(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::screen_record_autoedit(state, args)
        .await
        .into()
}

pub(super) async fn polish(state: &AppState, args: Value, actor: Actor) -> VerbResult {
    screen_record_polish(state, args, actor).await.into()
}

pub(super) async fn export(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::screen_record_export(state, args)
        .await
        .into()
}

pub(super) async fn copy_raw(state: &AppState, args: Value) -> VerbResult {
    crate::screen_record::screen_record_copy_raw(state, args)
        .await
        .into()
}
