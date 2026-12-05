use super::*;

pub(super) struct LinkedMedia {
    pub clip: String,
    pub track: String,
    pub duration_ms: u64,
}

impl LinkedMedia {
    pub fn move_steps(
        &self,
        primary_clip: &str,
        primary_track: &str,
        at_ms: u64,
        ripple: bool,
        placement: cut_core::edit::MovePlacement,
    ) -> Vec<cut_core::InverseOp> {
        // Both halves land at the same time with the same placement. With
        // overwrite, the counterpart replaces its own vacated slot or whatever
        // is under its new one, so no later clip moves on any track.
        let mut steps = vec![
            cut_core::InverseOp {
                verb: "edit.move".into(),
                args: json!({
                    "clip": primary_clip,
                    "to_track": primary_track,
                    "at_ms": at_ms,
                    "ripple": false,
                    "placement": placement.as_str(),
                }),
            },
            cut_core::InverseOp {
                verb: "edit.move".into(),
                args: json!({
                    "clip": self.clip,
                    "to_track": self.track,
                    "at_ms": at_ms,
                    "ripple": false,
                    "placement": placement.as_str(),
                }),
            },
        ];
        if ripple {
            steps.push(cut_core::InverseOp {
                verb: "edit._ripple_open_gap".into(),
                args: json!({
                    "exclude_tracks": [primary_track, self.track],
                    "at_ms": at_ms,
                    "duration_ms": self.duration_ms,
                }),
            });
        }
        steps
    }

    pub fn trim_steps(
        &self,
        primary_clip: &str,
        src_in_ms: Option<u64>,
        src_out_ms: Option<u64>,
    ) -> Vec<cut_core::InverseOp> {
        let trim_args = |clip: &str| {
            let mut args = serde_json::Map::new();
            args.insert("clip".into(), json!(clip));
            if let Some(value) = src_in_ms {
                args.insert("src_in_ms".into(), json!(value));
            }
            if let Some(value) = src_out_ms {
                args.insert("src_out_ms".into(), json!(value));
            }
            cut_core::InverseOp {
                verb: "edit.trim".into(),
                args: Value::Object(args),
            }
        };
        vec![trim_args(primary_clip), trim_args(&self.clip)]
    }
}

/// Resolve one exact imported A/V counterpart. Linkage is deliberately
/// inferred from the auto-placement shape rather than stored as a fragile
/// second identity model: opposite kind, same asset/source window, and the
/// same absolute timeline span. Ambiguity is a guardrail error, never a guess.
pub(super) async fn resolve_linked_media(
    state: &AppState,
    clip_id: &str,
    enabled: bool,
    verb: &str,
) -> Result<Option<LinkedMedia>, CutError> {
    if !enabled {
        return Ok(None);
    }
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let project = &store.project;
    cut_core::linked_media::resolve(project, clip_id, verb).map(|link| {
        link.map(|link| LinkedMedia {
            clip: link.clip,
            track: link.track,
            duration_ms: link.duration_ms,
        })
    })
}

pub(super) async fn resolve_ripple_move(
    state: &AppState,
    clip_id: &str,
) -> Result<Option<LinkedMedia>, CutError> {
    let guard = state.project.read().await;
    let project = &guard.as_ref().ok_or_else(no_project)?.project;
    Ok(
        cut_core::linked_media::resolve_for_ripple(project, clip_id, "edit.move")?
            .filter(|link| !project.track(&link.track).is_some_and(|track| track.locked))
            .map(|link| LinkedMedia {
                clip: link.clip,
                track: link.track,
                duration_ms: link.duration_ms,
            }),
    )
}
