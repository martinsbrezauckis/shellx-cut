//! Durable grouped, exact-hash offline-media relink operations.
//!
//! This deliberately changes only `Asset::path`.  It neither touches the
//! Library nor invalidates/regenerates derived media.  A single op carries the
//! complete group so reopening/replay is deterministic and there is no Ctrl-Z
//! promise for this metadata-recovery action.

use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const RELINK_GROUP_SCHEMA: &str = "shellx-cut/media-relink-group/1";
pub const RELINK_RECEIPT_SCHEMA: &str = "shellx-cut/media-relink-receipt/1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelinkGroupChange {
    pub asset_id: String,
    pub expected_hash: String,
    pub old_path: String,
    pub chosen_path: String,
}

#[derive(Debug, Clone)]
pub struct RelinkGroupCommit {
    pub changes: Vec<RelinkGroupChange>,
    pub op: OpRecord,
}

/// The bulk-relink contract accepts only a full, lowercase SHA-256 identity.
/// Sampled hashes (`sha256s:`) cannot prove a moved file is the same content.
pub fn is_exact_sha256(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// An imported asset may carry a full hash or the bounded hash used for large
/// files. Both forms must be complete, lowercase SHA-256 values.
pub fn is_usable_asset_hash(value: &str) -> bool {
    is_exact_sha256(value)
        || value.strip_prefix("sha256s:").is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

impl ProjectStore {
    /// Commit one all-or-nothing project-local relink metadata operation.
    ///
    /// The caller has already hashed and selected candidates.  Rechecking the
    /// preimage (asset id, path, exact stored hash) here is the final guard
    /// before the one durable append, so stale previews cannot partly apply.
    pub fn record_relink_group(
        &mut self,
        changes: Vec<RelinkGroupChange>,
        plan_hash: &str,
        project_identity: Value,
        actor: Actor,
        rationale: Option<String>,
    ) -> Result<RelinkGroupCommit, CutError> {
        if changes.is_empty() {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                "bulk relink requires at least one accepted asset",
                "the accepted asset list is empty",
            ).with_suggested_action("call media.relink_preview and select at least one eligible asset for media.relink_apply"));
        }
        if !is_exact_sha256(plan_hash) {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                "bulk relink plan hash is not a full SHA-256 value",
                "the supplied plan_hash does not identify a complete relink preview",
            ).with_suggested_action("call media.relink_preview again and pass its exact plan_hash to media.relink_apply"));
        }
        let mut seen = BTreeSet::new();
        let mut next = self.project.clone();
        for change in &changes {
            if !seen.insert(change.asset_id.as_str()) {
                return Err(CutError::new(
                    codes::INVALID_ARGS,
                    format!("bulk relink repeats asset '{}'", change.asset_id),
                    "the same file is listed more than once",
                )
                .with_suggested_action("Include each file only once in the relink request."));
            }
            if !is_exact_sha256(&change.expected_hash) {
                return Err(CutError::new(
                    codes::INVALID_ARGS,
                    format!("asset '{}' has no full SHA-256 identity", change.asset_id),
                    "this asset has only a sampled or missing source identity",
                ).with_suggested_action("re-import the source with media.import to establish a full hash, then preview the relink again"));
            }
            let asset = next.assets.get_mut(&change.asset_id).ok_or_else(|| {
                CutError::new(
                    codes::NOT_FOUND,
                    format!("no asset '{}'", change.asset_id),
                    "this asset is no longer in the open project",
                )
                .with_suggested_action(
                    "call media.relink_preview again and accept only current project assets",
                )
            })?;
            if asset.hash != change.expected_hash || asset.path != change.old_path {
                return Err(CutError::new(
                    codes::CONFLICT,
                    format!(
                        "asset '{}' changed since bulk-relink preview",
                        change.asset_id
                    ),
                    "the asset path or saved identity no longer matches the preview",
                ).with_suggested_action("call media.relink_preview again and review the new candidates before media.relink_apply"));
            }
            asset.path = change.chosen_path.clone();
            asset.full_file_digest = None;
        }
        let rec = OpRecord {
            op_id: self.log.next_id()?,
            ts: OpRecord::now_ts(),
            actor,
            verb: "media.relink_apply".into(),
            args: json!({
                "plan_hash": plan_hash,
                "accepted_assets": changes.iter().map(|change| change.asset_id.as_str()).collect::<Vec<_>>(),
            }),
            rationale,
            effects: vec![edit::fx(
                None,
                json!({
                    "schema": RELINK_GROUP_SCHEMA,
                    "project_identity": project_identity,
                    "plan_hash": plan_hash,
                    "relinks": changes.iter().map(|change| json!({
                        "asset_id": change.asset_id,
                        "expected_hash": change.expected_hash,
                        "old_path": change.old_path,
                        "chosen_path": change.chosen_path,
                        "disposition": "relinked",
                    })).collect::<Vec<_>>(),
                }),
            )],
            inverse: None,
            status: OpStatus::Applied,
        };
        self.commit_staged(next, &rec)?;
        Ok(RelinkGroupCommit { changes, op: rec })
    }
}

/// Recover the current B5 evidence directly from the durable project journal.
///
/// The relink result is deliberately not a second mutable project cache: the
/// grouped operation already contains its immutable preimage and chosen paths.
/// A package may consume this receipt only while that operation is the current
/// project revision; any later mutation must produce a fresh package plan.
pub fn current_relink_receipt(ops: &[OpRecord]) -> Result<Option<Value>, CutError> {
    let Some((index, op)) = ops.iter().enumerate().next_back() else {
        return Ok(None);
    };
    if op.verb != "media.relink_apply" || op.status != OpStatus::Applied {
        return Ok(None);
    }
    let pre_revision = index
        .checked_sub(1)
        .and_then(|previous| ops.get(previous))
        .map(|previous| previous.op_id.clone())
        .unwrap_or_else(|| "op_000000".to_string());
    let detail = op
        .effects
        .iter()
        .map(|effect| &effect.detail)
        .find(|detail| detail.get("schema").and_then(Value::as_str) == Some(RELINK_GROUP_SCHEMA))
        .ok_or_else(|| replay_corrupt(op, "bulk relink effect payload is missing"))?;
    let project_identity = detail
        .get("project_identity")
        .cloned()
        .filter(Value::is_object)
        .ok_or_else(|| replay_corrupt(op, "bulk relink effect has no project identity"))?;
    let plan_hash = detail
        .get("plan_hash")
        .and_then(Value::as_str)
        .filter(|value| is_exact_sha256(value))
        .ok_or_else(|| replay_corrupt(op, "bulk relink effect has no exact plan hash"))?;
    let changes: Vec<RelinkGroupChange> = serde_json::from_value(
        detail
            .get("relinks")
            .cloned()
            .ok_or_else(|| replay_corrupt(op, "bulk relink effect is missing relinks"))?,
    )
    .map_err(|error| replay_corrupt(op, format!("bulk relink effect is invalid: {error}")))?;
    if changes.is_empty() {
        return Err(replay_corrupt(op, "bulk relink effect has no relinks"));
    }
    let mut seen = BTreeSet::new();
    let assets = changes
        .into_iter()
        .map(|change| {
            if !seen.insert(change.asset_id.clone())
                || !is_exact_sha256(&change.expected_hash)
                || change.chosen_path.is_empty()
            {
                return Err(replay_corrupt(
                    op,
                    "bulk relink effect has an invalid receipt asset row",
                ));
            }
            Ok(json!({
                "asset": change.asset_id,
                "expected_hash": change.expected_hash,
                "chosen": {"path": change.chosen_path, "sha256": change.expected_hash},
                "disposition": "relinked",
            }))
        })
        .collect::<Result<Vec<_>, CutError>>()?;
    Ok(Some(json!({
        "schema": RELINK_RECEIPT_SCHEMA,
        "immutable": true,
        "project_identity": project_identity,
        "pre_revision": pre_revision,
        "post_revision": op.op_id,
        "plan_hash": plan_hash,
        "grouped_op_id": op.op_id,
        "assets": assets,
        "scope": {
            "library_transaction": false,
            "import_or_proxy_job": false,
            "undo": "not_promised",
        },
    })))
}

pub(super) fn replay_group(project: &mut Project, op: &OpRecord) -> Result<(), CutError> {
    let detail = op
        .effects
        .iter()
        .map(|effect| &effect.detail)
        .find(|detail| detail.get("schema").and_then(Value::as_str) == Some(RELINK_GROUP_SCHEMA))
        .ok_or_else(|| replay_corrupt(op, "bulk relink effect payload is missing"))?;
    let changes: Vec<RelinkGroupChange> = serde_json::from_value(
        detail
            .get("relinks")
            .cloned()
            .ok_or_else(|| replay_corrupt(op, "bulk relink effect is missing relinks"))?,
    )
    .map_err(|error| replay_corrupt(op, format!("bulk relink effect is invalid: {error}")))?;
    if changes.is_empty() {
        return Err(replay_corrupt(op, "bulk relink effect has no relinks"));
    }
    let mut seen = BTreeSet::new();
    for change in &changes {
        if !seen.insert(change.asset_id.as_str()) || !is_exact_sha256(&change.expected_hash) {
            return Err(replay_corrupt(
                op,
                "bulk relink effect has duplicate or non-exact assets",
            ));
        }
        let asset = project.assets.get_mut(&change.asset_id).ok_or_else(|| {
            replay_corrupt(
                op,
                format!("bulk relink asset '{}' is missing", change.asset_id),
            )
        })?;
        // An old project cache can be reconstructed only if the immutable
        // journal's preimage is coherent.  Do not silently repoint wrong media.
        if asset.hash != change.expected_hash || asset.path != change.old_path {
            return Err(replay_corrupt(
                op,
                format!(
                    "bulk relink preimage for '{}' does not match replay state",
                    change.asset_id
                ),
            ));
        }
        asset.path = change.chosen_path.clone();
        asset.full_file_digest = None;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact() -> String {
        format!("sha256:{}", "a".repeat(64))
    }

    #[test]
    fn repeated_relink_explains_how_to_fix_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::create(dir.path(), "demo", None).unwrap();
        let change = RelinkGroupChange {
            asset_id: "a1".into(),
            expected_hash: exact(),
            old_path: "/gone.mov".into(),
            chosen_path: "/found.mov".into(),
        };
        // The first item must be a known asset for the duplicate check to be reached.
        store.project.assets.insert(
            "a1".into(),
            Asset {
                full_file_digest: None,
                path: "/gone.mov".into(),
                hash: exact(),
                probe: None,
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
        );
        let error = store
            .record_relink_group(
                vec![change.clone(), change],
                &format!("sha256:{}", "b".repeat(64)),
                json!({"schema": "shellx-cut/project-identity/1", "id": "test"}),
                Actor::system(),
                None,
            )
            .unwrap_err();
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Include each file only once in the relink request.")
        );
    }

    #[test]
    fn grouped_relink_is_one_durable_op_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::create(dir.path(), "demo", None).unwrap();
        let (asset_id, _) = store
            .record_import(
                Some("a1".into()),
                Asset {
                    full_file_digest: None,
                    path: "/gone/one.mov".into(),
                    hash: exact(),
                    probe: None,
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
        assert_eq!(asset_id, "a1");
        let prior = store.log.read_all().unwrap().len();
        let committed = store
            .record_relink_group(
                vec![RelinkGroupChange {
                    asset_id: "a1".into(),
                    expected_hash: exact(),
                    old_path: "/gone/one.mov".into(),
                    chosen_path: "/restored/one.mov".into(),
                }],
                &format!("sha256:{}", "b".repeat(64)),
                json!({"schema": "shellx-cut/project-identity/1", "id": "test"}),
                Actor::system(),
                None,
            )
            .unwrap();
        assert_eq!(store.log.read_all().unwrap().len(), prior + 1);
        assert!(committed.op.inverse.is_none());
        assert_eq!(store.project.assets["a1"].path, "/restored/one.mov");
        let receipt = store.current_relink_receipt().unwrap().unwrap();
        assert_eq!(receipt["schema"], RELINK_RECEIPT_SCHEMA);
        assert_eq!(receipt["grouped_op_id"], committed.op.op_id);
        assert_eq!(receipt["assets"][0]["chosen"]["path"], "/restored/one.mov");
        let reopened = ProjectStore::open(&store.dir).unwrap();
        assert_eq!(reopened.project.assets["a1"].path, "/restored/one.mov");
        assert_eq!(reopened.current_relink_receipt().unwrap(), Some(receipt));
    }

    #[test]
    fn first_operation_receipt_uses_the_defensive_baseline_sentinel() {
        let op = OpRecord {
            op_id: "op_000001".into(),
            ts: OpRecord::now_ts(),
            actor: Actor::system(),
            verb: "media.relink_apply".into(),
            args: json!({}),
            rationale: None,
            effects: vec![edit::fx(
                None,
                json!({
                    "schema": RELINK_GROUP_SCHEMA,
                    "project_identity": {"schema": "shellx-cut/project-identity/1", "id": "test"},
                    "plan_hash": exact(),
                    "relinks": [{
                        "asset_id": "a1",
                        "expected_hash": exact(),
                        "old_path": "/gone/one.mov",
                        "chosen_path": "/restored/one.mov",
                    }],
                }),
            )],
            inverse: None,
            status: OpStatus::Applied,
        };

        let receipt = current_relink_receipt(&[op]).unwrap().unwrap();
        assert_eq!(receipt["pre_revision"], "op_000000");
    }
}
