//! Durable undo and redo navigation.
use super::*;

impl ProjectStore {
    /// Step the linear history cursor back one edit and set the timeline to that
    /// older state. Fixes the oscillation bug: undoing twice lands on a
    /// strictly OLDER state — never the redo — because the cursor moves, the tip
    /// does not. Appends one `project.undo` nav op (itself not a history edit).
    /// Refuses with a clean guardrail at the baseline (nothing to undo).
    pub fn undo(&mut self, actor: Actor) -> Result<OpRecord, CutError> {
        if self.undo_pos == 0 {
            return Err(CutError::new(
                codes::GUARDRAIL,
                "nothing to undo — already at the start of the edit history",
                "there is no earlier edit in this sequence",
            )
            .with_suggested_action(
                "make a new edit, or call project.redo to step forward through undone edits",
            ));
        }
        let leaving = self.undo_history[self.undo_pos].clone();
        let (removed_assets, removed_checkpoint, camera_placement, restore_assets) = {
            let journal = self.log.replay_view()?;
            let all = journal.records();
            let camera_assets = atomic_camera_placement::assets_for_history(all, &leaving)?;
            let camera_placement = camera_assets.is_some();
            (
                camera_assets.or(motion_assets_for_op(all, &leaving)?),
                motion_checkpoint_for_op(all, &leaving)?,
                camera_placement,
                restore_removed_assets(all, &leaving),
            )
        };
        let target_pos = self.undo_pos - 1;
        let target = self.undo_history[target_pos].clone();
        let mut extra = serde_json::Map::new();
        extra.insert("to_op".into(), json!(target));
        extra.insert("cursor".into(), json!(target_pos));
        if let Some(assets) = removed_assets {
            if camera_placement {
                let retained: BTreeMap<String, Asset> = assets
                    .keys()
                    .filter_map(|id| {
                        self.project
                            .assets
                            .get(id)
                            .map(|asset| (id.clone(), asset.clone()))
                    })
                    .collect();
                extra.insert("camera_removed_from_op".into(), json!(leaving));
                extra.insert(
                    "camera_removed_asset_values".into(),
                    serde_json::to_value(retained)?,
                );
            }
            extra.insert(
                "removed_assets".into(),
                serde_json::to_value(assets.keys().collect::<Vec<_>>())?,
            );
        }
        if let Some(checkpoint) = removed_checkpoint {
            extra.insert("removed_checkpoints".into(), json!([checkpoint.id]));
        }
        // Undo of a restore that removed assets puts them back with the
        // timeline it gives back.
        if let Some(values) = restore_assets.and_then(|(_, values)| values) {
            extra.insert("restored_assets".into(), values);
        }
        let result = self.set_timeline_as_of(
            &target,
            "project.undo",
            json!({ "to_op": target }),
            Some("undo".into()),
            actor,
            extra,
        )?;
        self.undo_pos = target_pos;
        self.tip_group = None;
        Ok(result)
    }

    /// Step the linear history cursor FORWARD one edit (re-applying an undone
    /// edit) and set the timeline to that state. Appends one `project.redo`
    /// nav op. Refuses with a clean guardrail at the tip (nothing to redo).
    pub fn redo(&mut self, actor: Actor) -> Result<OpRecord, CutError> {
        if self.undo_pos + 1 >= self.undo_history.len() {
            return Err(CutError::new(
                codes::GUARDRAIL,
                "nothing to redo — already at the latest edit",
                "there is no undone edit ahead of the current position",
            )
            .with_suggested_action(
                "make a new timeline edit, or use project.undo before calling project.redo",
            ));
        }
        let target_pos = self.undo_pos + 1;
        let target = self.undo_history[target_pos].clone();
        let restored_assets = {
            let journal = self.log.replay_view()?;
            let all = journal.records();
            let camera_assets = atomic_camera_placement::assets_for_history(all, &target)?;
            let camera_placement = camera_assets.is_some();
            let mut assets = camera_assets.or(motion_assets_for_op(all, &target)?);
            if camera_placement {
                if let Some(saved) = all
                    .iter()
                    .rev()
                    .filter(|op| op.verb == "project.undo")
                    .flat_map(|op| &op.effects)
                    .map(|effect| &effect.detail)
                    .find(|detail| {
                        detail.get("camera_removed_from_op").and_then(Value::as_str)
                            == Some(target.as_str())
                    })
                    .and_then(|detail| detail.get("camera_removed_asset_values"))
                {
                    assets = Some(serde_json::from_value(saved.clone())?);
                }
            }
            (
                assets,
                motion_checkpoint_for_op(all, &target)?,
                restore_removed_assets(all, &target),
            )
        };
        let (restored_assets, restored_checkpoint, restore_assets) = restored_assets;
        let mut extra = serde_json::Map::new();
        extra.insert("to_op".into(), json!(target));
        extra.insert("cursor".into(), json!(target_pos));
        if let Some(assets) = restored_assets {
            extra.insert("restored_assets".into(), serde_json::to_value(assets)?);
        }
        // Redo of a restore that removed assets removes them again.
        if let Some((ids, _)) = restore_assets {
            extra.insert("removed_assets".into(), ids);
        }
        if let Some(checkpoint) = restored_checkpoint {
            extra.insert("restored_checkpoints".into(), json!([checkpoint]));
        }
        let result = self.set_timeline_as_of(
            &target,
            "project.redo",
            json!({ "to_op": target }),
            Some("redo".into()),
            actor,
            extra,
        )?;
        self.undo_pos = target_pos;
        self.tip_group = None;
        Ok(result)
    }
}

/// The assets a history-step restore removed: their ids and, when recorded,
/// their values. `None` for every other record.
fn restore_removed_assets(all: &[OpRecord], op_id: &str) -> Option<(Value, Option<Value>)> {
    let op = all.iter().find(|op| op.op_id == op_id)?;
    if !ProjectStore::is_history_restore(op) {
        return None;
    }
    let detail = op
        .effects
        .iter()
        .map(|effect| &effect.detail)
        .find(|detail| detail.contains_key("removed_assets"))?;
    Some((
        detail.get("removed_assets").cloned()?,
        detail.get("removed_asset_values").cloned(),
    ))
}
