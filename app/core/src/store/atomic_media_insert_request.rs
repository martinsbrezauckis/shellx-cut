//! Request validation and optional track topology for one atomic media insert.

use super::*;
use crate::types::TrackKind;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AtomicMediaInsertTrack {
    pub id: String,
    pub kind: TrackKind,
    pub visible: bool,
}

#[derive(Debug, Clone)]
pub struct AtomicMediaInsert {
    pub idempotency_key: String,
    pub asset: Asset,
    pub insert: Value,
    pub binding: Value,
    /// When present, this exact topology is created in the same committed
    /// operation as the asset and clip. It is intentionally create-only: an
    /// existing id is a conflicting owner, never an orphan to adopt.
    pub track: Option<AtomicMediaInsertTrack>,
}

pub(super) fn validate_request(request: &AtomicMediaInsert, actor: &Actor) -> Result<(), CutError> {
    if !is_lower_hex_sha256(&request.idempotency_key) {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "The media placement key is invalid",
            "the key is not the lowercase SHA-256 of the exact placement",
        )
        .with_suggested_action("Pass the lowercase SHA-256 of the exact placement as the key."));
    }
    if actor.request.is_none() {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "The media placement request is missing its identity",
            "the request has no saved identity details",
        )
        .with_suggested_action(
            "Provide request_id, fingerprint, and the current expected_revision for the placement.",
        ));
    }
    if !request.binding.is_object() {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "The media placement details must be an object",
            "the source and destination details are not an object",
        )
        .with_suggested_action(
            "Provide the source and destination details as an object in binding.",
        ));
    }
    if !request.insert.is_object() || request.insert.get("asset").is_some() {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "atomic media insert has an invalid insert payload",
            "the insert payload is not an object or it selects an asset id reserved for this transaction",
        ).with_suggested_action("pass edit.insert fields as an object without asset; the import assigns its asset id"));
    }
    if let Some(track) = &request.track {
        validate_track(track)?;
    }
    Ok(())
}

pub(super) fn apply_track(
    project: &mut Project,
    track: Option<&AtomicMediaInsertTrack>,
    pinned: Option<&mut crate::rebase::PinnedIds>,
) -> Result<Vec<OpEffect>, CutError> {
    let Some(track) = track else {
        return Ok(Vec::new());
    };
    validate_track(track)?;
    let args = json!({"kind": track.kind, "id": track.id});
    let mut effects = match pinned {
        Some(pinned) => apply_edit_verb_pinned(project, "edit.add_track", &args, Some(pinned))?,
        None => apply_edit_verb(project, "edit.add_track", &args)?,
    };
    if !track.visible {
        effects.extend(apply_edit_verb(
            project,
            "edit.track_visible",
            &json!({"track": track.id, "on": false}),
        )?);
    }
    Ok(effects)
}

fn validate_track(track: &AtomicMediaInsertTrack) -> Result<(), CutError> {
    if track.id.trim().is_empty() || track.kind == TrackKind::Caption {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "atomic media insert track topology is invalid",
            "the destination track id is empty or has caption kind",
        )
        .with_suggested_action("pass a non-empty video or audio track id for the imported media"));
    }
    Ok(())
}

#[cfg(test)]
mod action_tests {
    use super::*;

    #[test]
    fn invalid_key_explains_the_required_value() {
        let request = AtomicMediaInsert {
            idempotency_key: "bad".into(),
            asset: Asset {
                full_file_digest: None,
                path: "clip.mp4".into(),
                hash: "hash".into(),
                probe: None,
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
            insert: json!({}),
            binding: json!({}),
            track: None,
        };
        let error = validate_request(&request, &Actor::system()).unwrap_err();
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Pass the lowercase SHA-256 of the exact placement as the key.")
        );
    }
    #[test]
    fn ambiguous_history_suggests_recovery() {
        let request = AtomicMediaInsert {
            idempotency_key: "a".repeat(64),
            asset: Asset {
                full_file_digest: None,
                path: "clip.mp4".into(),
                hash: "hash".into(),
                probe: None,
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
            insert: json!({}),
            binding: json!({}),
            track: None,
        };
        let error =
            super::super::atomic_media_insert::one_prior_op(&[], &[], &request).unwrap_err();
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Report this message and restore an earlier project copy before retrying.")
        );
    }
}
