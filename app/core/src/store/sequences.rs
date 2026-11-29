//! Project sequence creation, selection, renaming, and deletion.

use super::ProjectStore;
use crate::edit;
use crate::error::{codes, CutError};
use crate::ops::{Actor, OpRecord, OpStatus};
use crate::types::{Sequence, DEFAULT_SEQUENCE_ID};
use serde_json::{json, Value};

impl ProjectStore {
    fn validate_sequence_name(
        &self,
        name: &str,
        except_id: Option<&str>,
    ) -> Result<String, CutError> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                "sequence name must contain 1 to 80 characters",
                "the sequence name is empty or longer than 80 characters",
            )
            .with_suggested_action(
                "use a sequence name of 1 to 80 characters, such as Main edit",
            ));
        }
        let conflicts_with_implicit_main = self.project.sequences.is_empty()
            && except_id != Some(DEFAULT_SEQUENCE_ID)
            && name.eq_ignore_ascii_case("Main");
        if conflicts_with_implicit_main
            || self.project.sequences.iter().any(|sequence| {
                Some(sequence.id.as_str()) != except_id && sequence.name.eq_ignore_ascii_case(name)
            })
        {
            return Err(CutError::new(
                codes::CONFLICT,
                format!("a sequence named '{name}' already exists"),
                "sequence names must be unique in this project",
            )
            .with_suggested_action(
                "choose another name for project.sequence_create or project.sequence_rename",
            ));
        }
        Ok(name.to_string())
    }

    /// Create and activate an empty sequence or a duplicate of the active one.
    /// The full allocated snapshot rides in the effect for deterministic replay.
    pub fn sequence_create(
        &mut self,
        name: &str,
        duplicate_active: bool,
        actor: Actor,
        rationale: Option<String>,
    ) -> Result<(Sequence, OpRecord), CutError> {
        let name = self.validate_sequence_name(name, None)?;
        let historical_max = {
            let journal = self.log.replay_view()?;
            journal
                .records()
                .iter()
                .filter(|op| op.verb == "project.sequence_create")
                .filter_map(|op| {
                    op.effects
                        .iter()
                        .find_map(|effect| effect.detail.get("sequence"))
                        .and_then(|sequence| sequence.get("id"))
                        .and_then(Value::as_str)
                        .and_then(|id| id.strip_prefix("seq"))
                        .and_then(|id| id.parse::<u64>().ok())
                })
                .max()
                .unwrap_or(1)
        };
        let id = format!("seq{}", historical_max + 1);
        let mut next = self.project.clone();
        let sequence = next.create_sequence_snapshot(id, name, duplicate_active);
        let rec = OpRecord {
            op_id: self.log.next_id()?,
            ts: OpRecord::now_ts(),
            actor,
            verb: "project.sequence_create".into(),
            args: json!({
                "name": sequence.name,
                "from": if duplicate_active { "active" } else { "empty" },
            }),
            rationale,
            effects: vec![edit::fx(None, json!({"sequence": sequence}))],
            inverse: None,
            status: OpStatus::Applied,
        };
        self.commit_staged(next, &rec)?;
        let sequence = self
            .project
            .sequences
            .iter()
            .find(|candidate| candidate.id == self.project.active_sequence)
            .cloned()
            .expect("created sequence is active");
        Ok((sequence, rec))
    }

    pub fn sequence_switch(
        &mut self,
        id: &str,
        actor: Actor,
        rationale: Option<String>,
    ) -> Result<OpRecord, CutError> {
        if id == self.project.active_sequence {
            return Err(CutError::new(
                codes::GUARDRAIL,
                format!("sequence '{id}' is already active"),
                "the requested sequence is the one already open",
            )
            .with_suggested_action(
                "continue editing this sequence, or pass a different id from project.sequence_list",
            ));
        }
        let mut next = self.project.clone();
        if !next.switch_sequence(id) {
            return Err(CutError::new(
                codes::NOT_FOUND,
                format!("sequence '{id}' does not exist"),
                "the requested sequence id is not in this project",
            )
            .with_suggested_action(
                "call project.sequence_list and pass one of its ids to project.sequence_switch",
            ));
        }
        let rec = OpRecord {
            op_id: self.log.next_id()?,
            ts: OpRecord::now_ts(),
            actor,
            verb: "project.sequence_switch".into(),
            args: json!({"id": id}),
            rationale,
            effects: vec![edit::fx(None, json!({"active_sequence": id}))],
            inverse: None,
            status: OpStatus::Applied,
        };
        self.commit_staged(next, &rec)?;
        Ok(rec)
    }

    pub fn sequence_rename(
        &mut self,
        id: &str,
        name: &str,
        actor: Actor,
        rationale: Option<String>,
    ) -> Result<OpRecord, CutError> {
        let name = self.validate_sequence_name(name, Some(id))?;
        let mut next = self.project.clone();
        next.ensure_sequence_bank();
        let sequence = next
            .sequences
            .iter_mut()
            .find(|sequence| sequence.id == id)
            .ok_or_else(|| {
                CutError::new(
                    codes::NOT_FOUND,
                    format!("sequence '{id}' does not exist"),
                    "the requested sequence id is not in this project",
                )
                .with_suggested_action(
                    "call project.sequence_list and pass one of its ids to project.sequence_rename",
                )
            })?;
        sequence.name = name.clone();
        let rec = OpRecord {
            op_id: self.log.next_id()?,
            ts: OpRecord::now_ts(),
            actor,
            verb: "project.sequence_rename".into(),
            args: json!({"id": id, "name": name}),
            rationale,
            effects: vec![edit::fx(None, json!({"sequence_id": id, "name": name}))],
            inverse: None,
            status: OpStatus::Applied,
        };
        self.commit_staged(next, &rec)?;
        Ok(rec)
    }

    pub fn sequence_delete(
        &mut self,
        id: &str,
        actor: Actor,
        rationale: Option<String>,
    ) -> Result<OpRecord, CutError> {
        if id == self.project.active_sequence {
            return Err(CutError::new(
                codes::GUARDRAIL,
                "the active sequence cannot be deleted",
                "this sequence is currently open for editing",
            )
            .with_suggested_action(
                "Call project.sequence_create if this is the only sequence; otherwise switch to another sequence, then call project.sequence_delete again.",
            ));
        }
        let mut next = self.project.clone();
        next.ensure_sequence_bank();
        let before = next.sequences.len();
        next.sequences.retain(|sequence| sequence.id != id);
        if next.sequences.len() == before {
            return Err(CutError::new(
                codes::NOT_FOUND,
                format!("sequence '{id}' does not exist"),
                "the requested sequence id is not in this project",
            )
            .with_suggested_action(
                "call project.sequence_list and pass one of its ids to project.sequence_delete",
            ));
        }
        let rec = OpRecord {
            op_id: self.log.next_id()?,
            ts: OpRecord::now_ts(),
            actor,
            verb: "project.sequence_delete".into(),
            args: json!({"id": id}),
            rationale,
            effects: vec![edit::fx(None, json!({"deleted_sequence": id}))],
            inverse: None,
            status: OpStatus::Applied,
        };
        self.commit_staged(next, &rec)?;
        Ok(rec)
    }
}
