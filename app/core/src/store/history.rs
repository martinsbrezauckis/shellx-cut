//! Durable linear undo/redo history reconstruction and live bookkeeping.

use super::*;

/// Effect marker of a `project.revert` that is ONE history step (a restore a
/// person or an agent asked for). Records without it keep their old meaning.
pub(super) const RESTORE_STEP: &str = "history_step";
/// Effect marker of an internal rollback revert: its recorded `cursor` is the
/// step before the failed operation, and the steps after it are dropped.
pub(super) const ROLLBACK: &str = "rollback";

#[derive(Default)]
struct HistoryState {
    ids: Vec<String>,
    pos: usize,
    last_group: Option<String>,
}

impl HistoryState {
    fn baseline(op: &OpRecord) -> Self {
        Self {
            ids: vec![op.op_id.clone()],
            ..Self::default()
        }
    }
}

/// Read the same effect as portable replay. Project omits the default ID.
pub(super) fn package_sequence(op: &OpRecord) -> Result<&str, CutError> {
    let project = op
        .effects
        .iter()
        .map(|effect| &effect.detail)
        .find(|detail| {
            detail.get("schema").and_then(Value::as_str) == Some(PORTABLE_SNAPSHOT_SCHEMA)
        })
        .and_then(|detail| detail.get("project"))
        .ok_or_else(|| replay_corrupt(op, "portable snapshot project is missing"))?;
    Ok(project
        .get("active_sequence")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_SEQUENCE_ID))
}

impl ProjectStore {
    /// Rebuild a sequence's forward-edit history and logical navigation cursor
    /// from the immutable journal.
    pub(super) fn history_state_from_log(
        log: &OpLog,
        active_sequence: &str,
    ) -> Result<(Vec<String>, usize), CutError> {
        let journal = log.replay_view()?;
        Self::history_state_from_records(journal.records(), active_sequence, None)
    }

    /// Derive post-append navigation before the append becomes durable. The
    /// record is already schema-validated by the caller, so this eliminates a
    /// fallible history-rebuild path after `sync_data`.
    pub(super) fn history_state_after_append(
        log: &OpLog,
        active_sequence: &str,
        appended: &OpRecord,
    ) -> Result<(Vec<String>, usize), CutError> {
        let journal = log.replay_view()?;
        Self::history_state_from_records(journal.records(), active_sequence, Some(appended))
    }

    fn history_state_from_records(
        ops: &[OpRecord],
        active_sequence: &str,
        appended: Option<&OpRecord>,
    ) -> Result<(Vec<String>, usize), CutError> {
        let mut histories: BTreeMap<String, HistoryState> = BTreeMap::new();
        let mut current = DEFAULT_SEQUENCE_ID.to_string();
        if let Some(first) = ops.first() {
            if first.verb != "project.create" {
                return Err(CutError::new(
                    codes::INVALID_ARGS,
                    "The project history cannot be read",
                    format!("the first history entry is '{}' rather than project creation", first.verb),
                )
                .with_suggested_action("Restore an earlier project copy, and report the first history entry shown in this message."));
            }
            histories.insert(current.clone(), HistoryState::baseline(first));
        }
        let mut packaged = false;
        for op in ops.iter().chain(appended) {
            match op.verb.as_str() {
                "project.package_create" => {
                    // The snapshot replaces the empty project, including its history.
                    current = package_sequence(op)?.to_owned();
                    histories.clear();
                    histories.insert(current.clone(), HistoryState::baseline(op));
                    packaged = true;
                    continue;
                }
                "project.sequence_create" => {
                    let id = op
                        .effects
                        .iter()
                        .find_map(|effect| effect.detail.get("sequence"))
                        .and_then(|sequence| sequence.get("id"))
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            CutError::new(
                                codes::INVALID_ARGS,
                                "A sequence is missing from project history",
                                format!("history entry '{}' has no sequence ID", op.op_id),
                            )
                            .with_suggested_action("Restore an earlier project copy, and report the history entry ID shown in this message.")
                        })?;
                    current = id.to_string();
                    histories.insert(current.clone(), HistoryState::baseline(op));
                    continue;
                }
                "project.sequence_switch" => {
                    let id = op.args.get("id").and_then(Value::as_str).ok_or_else(|| {
                        CutError::new(
                            codes::INVALID_ARGS,
                            "A sequence change is missing from project history",
                            format!("history entry '{}' has no sequence ID", op.op_id),
                        )
                        .with_suggested_action("Restore an earlier project copy, and report the history entry ID shown in this message.")
                    })?;
                    current = id.to_string();
                    // An inactive packaged sequence first materializes at its
                    // first switch. Replaying that prefix restores its own timeline.
                    let entry = histories.entry(current.clone());
                    let history = if packaged {
                        entry.or_insert_with(|| HistoryState::baseline(op))
                    } else {
                        entry.or_default()
                    };
                    history.last_group = None;
                    continue;
                }
                "project.undo" | "project.redo" => {
                    Self::apply_navigation_record(
                        histories.entry(current.clone()).or_default(),
                        op,
                    )?;
                    continue;
                }
                // A restore that is a history step is pushed below like any
                // edit; an older revert (and an internal rollback) only moves
                // the cursor it recorded, as it did when it was written.
                "project.revert" if !Self::is_history_restore(op) => {
                    let history = histories.entry(current.clone()).or_default();
                    if let Some(cursor) = Self::recorded_cursor(op) {
                        Self::validate_cursor(history, op, cursor, "revert")?;
                        history.pos = cursor;
                        if Self::has_marker(op, ROLLBACK) {
                            history.ids.truncate(cursor + 1);
                        }
                    }
                    history.last_group = None;
                    continue;
                }
                _ => {}
            }
            if !Self::is_history_edit(op)? {
                continue;
            }
            let history = histories.entry(current.clone()).or_default();
            history.ids.truncate(history.pos.saturating_add(1));
            let group = op.group_id();
            let merge = group.is_some()
                && group == history.last_group.as_deref()
                && !history.ids.is_empty();
            if merge {
                if let Some(last) = history.ids.last_mut() {
                    *last = op.op_id.clone();
                }
            } else {
                history.ids.push(op.op_id.clone());
                history.pos = history.ids.len() - 1;
            }
            history.last_group = group.map(str::to_string);
        }
        let history = histories.remove(active_sequence).unwrap_or_default();
        Ok((history.ids, history.pos))
    }

    fn recorded_cursor(op: &OpRecord) -> Option<usize> {
        op.effects
            .iter()
            .find_map(|effect| effect.detail.get("cursor"))
            .and_then(Value::as_u64)
            .map(|cursor| cursor as usize)
    }

    fn validate_cursor(
        history: &HistoryState,
        op: &OpRecord,
        cursor: usize,
        kind: &str,
    ) -> Result<(), CutError> {
        if cursor < history.ids.len() {
            return Ok(());
        }
        Err(CutError::new(
            codes::INVALID_ARGS,
            format!("The {kind} history position cannot be read"),
            format!(
                "history entry '{}' records position {cursor} for {} history entries",
                op.op_id,
                history.ids.len()
            ),
        )
        .with_suggested_action("Restore an earlier project copy, and report the history entry ID shown in this message."))
    }

    fn apply_navigation_record(history: &mut HistoryState, op: &OpRecord) -> Result<(), CutError> {
        let cursor = Self::recorded_cursor(op)
            .or_else(|| {
                op.args
                    .get("to_op")
                    .and_then(Value::as_str)
                    .and_then(|target| history.ids.iter().position(|id| id == target))
            })
            .ok_or_else(|| {
                CutError::new(
                    codes::INVALID_ARGS,
                    "The saved history position cannot be read",
                    format!(
                        "history entry '{}' does not identify its target position",
                        op.op_id
                    ),
                )
                .with_suggested_action("Restore an earlier project copy, and report the history entry ID shown in this message.")
            })?;
        Self::validate_cursor(history, op, cursor, "history navigation")?;
        history.pos = cursor;
        history.last_group = None;
        Ok(())
    }

    /// True when `op` is a forward timeline edit that advances history. The
    /// generated mutation class folds metadata and durable navigation records
    /// out of the cursor without another local verb list; a restore marked as
    /// a history step is the one navigation record that is pushed.
    pub(super) fn is_history_edit(op: &OpRecord) -> Result<bool, CutError> {
        Ok(op.mutation_class()? == crate::MutationClass::Timeline || Self::is_history_restore(op))
    }

    /// A `project.revert` written as one history step.
    pub(super) fn is_history_restore(op: &OpRecord) -> bool {
        op.verb == "project.revert" && Self::has_marker(op, RESTORE_STEP)
    }

    fn has_marker(op: &OpRecord, marker: &str) -> bool {
        op.effects
            .iter()
            .any(|effect| effect.detail.get(marker) == Some(&Value::Bool(true)))
    }

    pub(super) fn record_history_commit(&mut self, op: &OpRecord, is_history_edit: bool) {
        if op.verb == "project.package_create" {
            self.undo_history = vec![op.op_id.clone()];
            self.undo_pos = 0;
            self.tip_group = None;
            return;
        }
        if !is_history_edit {
            return;
        }
        self.undo_history.truncate(self.undo_pos + 1);
        let group = op.group_id();
        let merge =
            group.is_some() && group == self.tip_group.as_deref() && !self.undo_history.is_empty();
        if merge {
            if let Some(last) = self.undo_history.last_mut() {
                *last = op.op_id.clone();
            }
        } else {
            self.undo_history.push(op.op_id.clone());
            self.undo_pos = self.undo_history.len() - 1;
        }
        self.tip_group = group.map(str::to_string);
    }
}

#[cfg(test)]
#[path = "history_restore_tests.rs"]
mod restore_tests;

#[cfg(test)]
mod action_tests {
    use super::*;

    #[test]
    fn history_start_error_suggests_recovery() {
        let op = OpRecord {
            op_id: "op_000001".into(),
            ts: String::new(),
            actor: Actor::system(),
            verb: "edit.insert".into(),
            args: json!({}),
            rationale: None,
            effects: Vec::new(),
            inverse: None,
            status: OpStatus::Applied,
        };
        let error = ProjectStore::history_state_from_records(&[op], "main", None).unwrap_err();
        assert_eq!(error.suggested_action.as_deref(), Some("Restore an earlier project copy, and report the first history entry shown in this message."));
    }
}
