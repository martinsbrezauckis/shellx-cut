//! Complete media claims written after a live import or relink.

use super::*;

impl ProjectStore {
    /// Save a complete digest after a live import or relink. Replay records the
    /// claim without opening the named source file.
    pub fn record_full_file_digest(
        &mut self,
        asset_id: &str,
        expected_path: &str,
        expected_hash: &str,
        digest: &str,
    ) -> Result<OpRecord, CutError> {
        if !is_exact_sha256(digest) {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                "The media check could not be saved",
                "the whole-file check did not return a complete digest",
            )
            .with_suggested_action("Relink this file or add it again to start a new check."));
        }
        let mut next = self.project.clone();
        let asset = next.assets.get_mut(asset_id).ok_or_else(|| {
            CutError::new(
                codes::CONFLICT,
                "The media changed during its check",
                "the asset is no longer in this project",
            )
            .with_suggested_action("Relink the file or add it again to start a new check.")
        })?;
        if asset.path != expected_path || asset.hash != expected_hash {
            return Err(CutError::new(
                codes::CONFLICT,
                "The media changed during its check",
                "the file or its saved identity changed before the check finished",
            )
            .with_suggested_action("Relink the file or add it again to start a new check."));
        }
        asset.full_file_digest = Some(digest.to_owned());
        let rec = OpRecord {
            op_id: self.log.next_id()?,
            ts: OpRecord::now_ts(),
            actor: Actor::system(),
            verb: "media.full_file_digest".into(),
            args: json!({"asset": asset_id}),
            rationale: None,
            effects: vec![edit::fx(
                None,
                json!({
                    "asset_id": asset_id,
                    "path": expected_path,
                    "hash": expected_hash,
                    "full_file_digest": digest,
                }),
            )],
            inverse: None,
            status: OpStatus::Applied,
        };
        self.commit_staged(next, &rec)?;
        Ok(rec)
    }
}

pub(super) fn replay(project: &mut Project, op: &OpRecord) -> Result<(), CutError> {
    let detail = op
        .effects
        .iter()
        .map(|effect| &effect.detail)
        .find(|detail| detail.get("full_file_digest").is_some())
        .ok_or_else(|| replay_corrupt(op, "whole-file check effect missing"))?;
    let id = detail
        .get("asset_id")
        .and_then(Value::as_str)
        .ok_or_else(|| replay_corrupt(op, "whole-file check asset missing"))?;
    let path = detail
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| replay_corrupt(op, "whole-file check path missing"))?;
    let hash = detail
        .get("hash")
        .and_then(Value::as_str)
        .ok_or_else(|| replay_corrupt(op, "whole-file check identity missing"))?;
    let digest = detail
        .get("full_file_digest")
        .and_then(Value::as_str)
        .filter(|digest| is_exact_sha256(digest))
        .ok_or_else(|| replay_corrupt(op, "whole-file check digest is invalid"))?;
    if let Some(asset) = project.assets.get_mut(id) {
        if asset.path == path && asset.hash == hash {
            asset.full_file_digest = Some(digest.to_owned());
        }
    }
    Ok(())
}
