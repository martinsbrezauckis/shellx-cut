//! Replay and undo of the camera placement records written by 0.6.200
//! candidates before a recording landed as one step.
//!
//! New recordings stage their camera inside one recording landing
//! (`recording_landing`); these records stay readable so projects written by
//! those builds open, undo and redo as before.
use super::*;
const CAMERA_DETAIL: &str = "atomic_camera_placement";

fn camera_detail(op: &OpRecord) -> Option<&Value> {
    op.effects
        .iter()
        .find_map(|effect| effect.detail.get(CAMERA_DETAIL))
}

pub(super) fn camera_assets(op: &OpRecord) -> Result<Option<BTreeMap<String, Asset>>, CutError> {
    let Some(detail) = camera_detail(op) else {
        return Ok(None);
    };
    let id = detail
        .get("asset_id")
        .and_then(Value::as_str)
        .ok_or_else(|| replay_corrupt(op, "camera asset id is missing"))?;
    let asset = detail.get("asset").filter(|asset| !asset.is_null());
    Ok(Some(match asset {
        Some(asset) => BTreeMap::from([(id.to_string(), serde_json::from_value(asset.clone())?)]),
        None => BTreeMap::new(),
    }))
}

pub(super) fn has_camera_detail(op: &OpRecord) -> bool {
    camera_detail(op).is_some()
}

/// Find camera-owned assets within the contiguous history action ending at `id`.
pub(super) fn assets_for_history(
    ops: &[OpRecord],
    id: &str,
) -> Result<Option<BTreeMap<String, Asset>>, CutError> {
    let Some(index) = ops.iter().position(|op| op.op_id == id) else {
        return Ok(None);
    };
    let end = &ops[index];
    if has_camera_detail(end) {
        return camera_assets(end);
    }
    let Some(group) = end.group_id() else {
        return Ok(None);
    };
    for op in ops[..index].iter().rev() {
        if matches!(
            op.verb.as_str(),
            "project.undo"
                | "project.redo"
                | "project.revert"
                | "project.sequence_switch"
                | "project.sequence_create"
        ) {
            break;
        }
        if !op.mutates_timeline()? {
            continue;
        }
        if op.group_id() != Some(group) {
            break;
        }
        if has_camera_detail(op) {
            return camera_assets(op);
        }
    }
    Ok(None)
}

pub(super) fn replay_camera(project: &mut Project, op: &OpRecord) -> Result<(), CutError> {
    let detail =
        camera_detail(op).ok_or_else(|| replay_corrupt(op, "camera placement is missing"))?;
    let mut next = project.clone();
    for (id, asset) in camera_assets(op)?.unwrap_or_default() {
        if next.assets.insert(id, asset).is_some() {
            return Err(replay_corrupt(op, "camera asset already exists"));
        }
    }
    let steps: Vec<InverseOp> = serde_json::from_value(
        detail
            .get("steps")
            .cloned()
            .ok_or_else(|| replay_corrupt(op, "camera placement steps are missing"))?,
    )?;
    let mut pinned = crate::rebase::PinnedIds::from_effects(&op.effects);
    for step in steps {
        apply_edit_verb_pinned(&mut next, &step.verb, &step.args, Some(&mut pinned))?;
    }
    *project = next;
    Ok(())
}
