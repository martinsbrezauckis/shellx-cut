//! Fake capture owner for admission/rollback tests. It never opens a display.
#[cfg(test)]
use super::created_project_rollback::{
    refused_fallback_reply, running_take_failure_reply, FallbackProjectTransaction, RollbackOutcome,
};
use super::*;
#[cfg(test)]
use crate::dispatch::snapshot;
use crate::state::AppState;

#[cfg(test)]
pub(super) async fn run(
    state: &AppState,
    actor: cut_core::Actor,
    needs_fallback: bool,
    duration_ms: Option<u64>,
    cadence: record_core::CaptureCadence,
    custom_capture: TestFallbackStartBehavior,
) -> Result<VerbResult, CutError> {
    let finish_pre_creation_err = |error| -> Result<VerbResult, CutError> {
        if needs_fallback {
            Ok(refused_fallback_reply(error, RollbackOutcome::NotCreated))
        } else {
            Err(error)
        }
    };
    let mut fallback_tx = if needs_fallback {
        match FallbackProjectTransaction::create(actor) {
            Ok(tx) => Some(tx),
            Err(failure) => return Ok(failure.into_reply()),
        }
    } else {
        None
    };
    let dir = if let Some(tx) = fallback_tx.as_ref() {
        tx.project_dir_path().to_path_buf()
    } else {
        match snapshot(state).await {
            Ok((_p, _e, dir, _at)) => dir,
            Err(error) => return finish_pre_creation_err(error),
        }
    };
    let capture_id = new_capture_id();
    let out_dir = match create_capture_dir(&dir, &capture_id) {
        Ok(out_dir) => {
            if let Some(tx) = fallback_tx.as_mut() {
                tx.note_capture_dir_created(capture_id.clone());
            }
            out_dir
        }
        Err(error) => {
            return if let Some(tx) = fallback_tx {
                let outcome = tx.rollback(state).await;
                Ok(refused_fallback_reply(error, outcome))
            } else {
                Err(error)
            };
        }
    };
    if let Err(error) = recovery::begin(&out_dir, &capture_id, &cadence)
        .and_then(|()| {
            publish_marker(
                &dir,
                &capture_id,
                &serde_json::to_vec_pretty(&json!({"pid": std::process::id()})).unwrap_or_default(),
            )
        })
        .and_then(|_marker_path| (custom_capture.capture_result)(&dir, &out_dir))
    {
        return if let Some(tx) = fallback_tx {
            let outcome = tx.rollback(state).await;
            Ok(refused_fallback_reply(error, outcome))
        } else {
            let _ = std::fs::remove_dir_all(&out_dir);
            Err(error)
        };
    }
    let mut payload = json!({
        "capture_id": capture_id,
        "out_dir": out_dir,
        "status": "recording",
        "duration_ms": duration_ms,
        "open_ended": duration_ms.is_none(),
        "cadence": cadence,
    });
    if let Some(tx) = fallback_tx {
        let committed = match tx.commit_after_start_success(state).await {
            Ok(committed) => committed,
            Err(error) => return Ok(running_take_failure_reply(error, &capture_id, duration_ms)),
        };
        payload["created_project"] = json!(true);
        payload["project_name"] = json!(committed.name);
        payload["project_identity"] = committed.identity;
    }
    Ok(VerbResult::ok(payload))
}

/// Start a live, bounded or open-ended screen recording. A selected camera is
/// an explicit Use-camera action; passive Doctor discovery never reaches the
/// native camera owner.
#[cfg(test)]
pub(crate) async fn screen_record_start(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    super::start_handler::screen_record_start_with_actor(state, args, cut_core::Actor::system())
        .await
}

#[cfg(test)]
pub(crate) struct TestFallbackStartBehavior {
    pub(crate) capture_result:
        Box<dyn FnOnce(&std::path::Path, &std::path::Path) -> Result<(), CutError> + Send>,
}

#[cfg(test)]
pub(crate) async fn screen_record_start_for_rollback_test(
    state: &AppState,
    args: Value,
    actor: cut_core::Actor,
    behavior: TestFallbackStartBehavior,
) -> Result<VerbResult, CutError> {
    super::start_handler::screen_record_start_inner(state, args, actor, Some(behavior), None).await
}

pub(super) struct TestRegionStartBehavior {
    pub(super) displays: Vec<super::region_geometry_source::RegionDisplayGeometry>,
    pub(super) capture_result: Box<
        dyn FnOnce(
                Option<&super::region_target::ValidatedRegionTarget>,
                &super::start_args::Args,
            ) -> Result<(), CutError>
            + Send,
    >,
}

pub(super) async fn start_region_test(
    state: &AppState,
    args: Value,
    behavior: TestRegionStartBehavior,
) -> Result<VerbResult, CutError> {
    super::start_handler::screen_record_start_inner(
        state,
        args,
        cut_core::Actor::system(),
        None,
        Some(behavior),
    )
    .await
}
