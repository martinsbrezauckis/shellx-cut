//! Hold the selected project from admission through the edit and receipt.
use super::PreparedRequest;
use crate::{registry::VerbSpec, state::AppState};
use cut_core::{error_codes, CutError, MutationClass, ProjectState, ProjectStore, VerbResult};
use std::future::Future;
use tokio::sync::MutexGuard;

tokio::task_local! {
    static EXPECTED_ORIGIN: String;
}

pub(crate) async fn with_expected_origin<F: Future>(
    expected: Option<String>,
    action: F,
) -> F::Output {
    match expected {
        Some(origin) => EXPECTED_ORIGIN.scope(origin, action).await,
        None => action.await,
    }
}

/// Check this immediately after taking the handler's project admission or commit lock.
pub(crate) fn ensure_current_origin(store: Option<&ProjectStore>) -> Result<(), CutError> {
    EXPECTED_ORIGIN
        .try_with(|expected| ensure_origin(store, Some(expected)))
        .unwrap_or(Ok(()))
}

pub(crate) fn supports(spec: &VerbSpec) -> bool {
    (spec.behavior.project_state != ProjectState::None
        && matches!(
            spec.behavior.mutation_class,
            MutationClass::Timeline
                | MutationClass::ProjectMetadata
                | MutationClass::AssetMetadata
                | MutationClass::Navigation
        ))
        || matches!(
            spec.name.as_str(),
            "agent.chat"
                | "assets.fetch"
                | "assets.generate"
                | "autopilot.run"
                | "export.ass"
                | "export.chapters"
                | "export.edl"
                | "export.otio"
                | "export.publish"
                | "export.srt"
                | "export.transcript"
                | "export.vtt"
                | "export.xml"
                | "render.final"
                | "export.audio"
                | "export.frame"
                | "export.gif"
                | "export.range"
                | "media.diarize"
                | "media.perception"
                | "media.probe"
                | "media.transcribe"
                | "motion.link.edit"
                | "motion.link.tracking.request"
                | "project.save"
                | "project.set_output_dir"
                | "recipe.run"
                | "screen_record.start"
                | "transcript.translate"
                | "voiceover.start"
        )
}

fn checks_in_handler(verb: &str) -> bool {
    matches!(
        verb,
        "agent.chat"
            | "assemble.broll"
            | "assets.fetch"
            | "assets.generate"
            | "audio.cleanup_voice"
            | "audio.dub"
            | "autopilot.run"
            | "captions.generate"
            | "captions.import"
            | "captions.translate"
            | "export.audio"
            | "export.frame"
            | "export.gif"
            | "export.range"
            | "generate.from_prompt"
            | "generate.insert"
            | "generate.storyboard"
            | "library.add_to_project"
            | "media.diarize"
            | "media.import"
            | "media.perception"
            | "media.probe"
            | "media.relink"
            | "media.relink_apply"
            | "media.transcribe"
            | "motion.apply_import"
            | "motion.link.edit"
            | "motion.link.refresh"
            | "motion.link.relink"
            | "motion.link.tracking.apply"
            | "motion.link.tracking.detach"
            | "motion.link.tracking.request"
            | "motion.script_to_cut"
            | "motion.template_to_cut"
            | "recipe.run"
            | "screen_record.polish"
            | "screen_record.recover"
            | "screen_record.start"
            | "screen_record.take_refresh"
            | "voiceover.start"
    )
}

pub(crate) struct Admission<'a> {
    // Drop the transition guard before waking the next controlled retry.
    _project_transition: Option<MutexGuard<'a, ()>>,
    _request: Option<MutexGuard<'a, ()>>,
    pub replayed: Option<VerbResult>,
}

pub(crate) async fn admit<'a>(
    state: &'a AppState,
    spec: &VerbSpec,
    prepared: &PreparedRequest,
) -> Result<Admission<'a>, CutError> {
    let request = if prepared.controlled {
        Some(state.request_gate.lock().await)
    } else {
        None
    };
    let project_transition = hold_origin(state, spec, prepared).await?;
    let replayed = if prepared.controlled || prepared.expected_origin.is_some() {
        super::preflight(state, &spec.name, prepared).await?
    } else {
        None
    };
    Ok(Admission {
        _project_transition: project_transition,
        _request: request,
        replayed,
    })
}

async fn hold_origin<'a>(
    state: &'a AppState,
    spec: &VerbSpec,
    prepared: &PreparedRequest,
) -> Result<Option<MutexGuard<'a, ()>>, CutError> {
    if prepared.expected_origin.is_none() {
        return Ok(None);
    }
    if !supports(spec) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "This command does not accept a project origin.",
            "The project origin guard is available for live editor actions.",
        )
        .with_suggested_action("Use a command that advertises the project origin guard."));
    }
    if checks_in_handler(&spec.name) {
        return Ok(None);
    }
    if prepared.controlled || prepared.actor.via == "agent.chat" {
        // A transition may already be waiting for a private Chat request.
        // Never block it while holding Chat's project access or the retry gate.
        return state.project_transition.try_lock().map(Some).map_err(|_| {
            CutError::new(
                error_codes::CONFLICT,
                "Cut is busy with another project action.",
                "Cut could not reserve the project for this edit.",
            )
            .with_suggested_action("Wait for the other action to finish and try again.")
        });
    }
    Ok(Some(state.project_transition.lock().await))
}

pub(super) fn ensure_origin(
    store: Option<&ProjectStore>,
    expected: Option<&str>,
) -> Result<(), CutError> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let identity = store.and_then(|store| crate::dispatch::path_free_project_identity(store).ok());
    if identity.is_some_and(|identity| identity["origin_path_sha256"] == expected) {
        return Ok(());
    }
    Err(CutError::new(
        error_codes::CONFLICT,
        "This edit belongs to a different project.",
        "Cut could not match the edit to the open project.",
    )
    .with_suggested_action("Return to the project where you started the edit and try again."))
}

#[test]
fn menu_exports_advertise_project_binding() {
    let state = AppState::new();
    for verb in [
        "export.ass",
        "export.chapters",
        "export.edl",
        "export.otio",
        "export.publish",
        "export.srt",
        "export.transcript",
        "export.vtt",
        "export.xml",
        "render.final",
    ] {
        let spec = state.registry.get(verb).unwrap();
        assert_eq!(
            spec.args["properties"]["expected_project_origin_sha256"]["type"], "string",
            "{verb}"
        );
    }
}
