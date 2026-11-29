use super::*;

/// Partition the op-log tail for one Agent Chat turn and compute its review
/// artifact. Only ops carrying this turn's unique proxy actor are claimed as
/// actions. Any other op in the tail makes whole-turn revert unsafe because
/// `project.revert{to}` deliberately restores the complete timeline prefix.
pub(super) async fn agent_chat_turn_review(
    state: &AppState,
    project_dir: &std::path::Path,
    ops_before: usize,
    baseline: &str,
    turn_actor_name: &str,
    turn_id: &str,
    checkpoint: Option<&str>,
) -> Result<(Vec<Value>, Value), CutError> {
    let (project, all) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        if store.dir != project_dir {
            return Err(CutError::new(
                error_codes::CONFLICT,
                "Agent Chat project changed before review",
                "the turn's edits cannot be reviewed against a different project",
            )
            .with_suggested_action(
                "Open the project where Agent Chat made these edits, then review that turn there.",
            ));
        }
        (store.project.clone(), store.log.read_all()?)
    };
    let tail = all.iter().skip(ops_before).collect::<Vec<_>>();
    let is_turn_op = |op: &&OpRecord| {
        op.actor.kind == cut_core::ActorKind::Agent
            && op.actor.name == turn_actor_name
            && op.actor.via == "agent.chat"
    };
    let actions = tail
        .iter()
        .filter(|op| is_turn_op(op))
        .map(|op| json!({"op_id": op.op_id, "verb": op.verb}))
        .collect::<Vec<_>>();
    let concurrent_actions = tail
        .iter()
        .filter(|op| !is_turn_op(op))
        .map(|op| {
            json!({
                "op_id": op.op_id,
                "verb": op.verb,
                "actor": op.actor,
            })
        })
        .collect::<Vec<_>>();
    let tip = all.last().map(|op| op.op_id.clone());
    let baseline_ref = baseline.to_string();
    let (diff, diff_error) = if !actions.is_empty() {
        match tip.as_ref() {
            Some(tip) => match cut_core::diff(&project, &all, &baseline_ref, tip) {
                Ok(summary) => (serde_json::to_value(summary).ok(), None),
                Err(error) => (None, Some(error.message)),
            },
            None => (None, Some("the turn has no history tip".to_string())),
        }
    } else {
        (None, None)
    };
    // Preset saves are journaled off the undo cursor. project.revert restores
    // timeline state, so it cannot undo a caption style preset replacement.
    let has_unrevertable_preset_save = tail.iter().any(|op| op.verb == "captions.save_style");
    let revert_safe = !actions.is_empty()
        && concurrent_actions.is_empty()
        && diff_error.is_none()
        && !has_unrevertable_preset_save;
    Ok((
        actions,
        json!({
            "turn_id": turn_id,
            "baseline": baseline,
            "checkpoint": checkpoint,
            "tip": tip,
            "diff": diff,
            "diff_error": diff_error,
            "revert_safe": revert_safe,
            "concurrent_actions": concurrent_actions,
        }),
    ))
}
