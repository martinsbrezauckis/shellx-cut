//! Saved inserts and replacements may omit the source window in their arguments even though
//! their own effect records it. Resolve it only during replay; live
//! edits still require an explicit range or a probed asset duration.
use super::*;

pub(super) fn apply(
    project: &mut Project,
    op: &OpRecord,
    verb: &str,
    args: &Value,
    pinned: &mut crate::rebase::PinnedIds,
) -> Result<Vec<OpEffect>, CutError> {
    if verb == "edit.replace" && args.get("source_out_ms").is_none_or(Value::is_null) {
        if let Some(end) = replacement_end(project, op, args)? {
            let mut resolved = args.clone();
            resolved["source_out_ms"] = json!(end);
            return replay_edit(project, verb, &resolved, Some(pinned));
        }
    }
    if verb != "edit.insert"
        || !args.is_object()
        || args.get("src_range_ms").is_some_and(|v| !v.is_null())
    {
        return replay_edit(project, verb, args, Some(pinned));
    }
    // Peek at the same allocation queue the insert will consume. This binds
    // lowered inserts to their own effect even when several share a track.
    // Do not consume the real queue or borrow a range from another operation.
    let clip_id = pinned.clone().next_added_clip();
    let effect = clip_id.as_deref().and_then(|id| {
        op.effects.iter().find(|effect| {
            effect.detail.get("added_clip").and_then(Value::as_str) == Some(id)
                && effect.track.as_deref() == args.get("track").and_then(Value::as_str)
        })
    });
    let Some(range) = effect.and_then(|effect| effect.detail.get("src_range_ms")) else {
        // Old journals without a recorded window retain the existing probe
        // fallback and the existing actionable refusal when no probe exists.
        return replay_edit(project, verb, args, Some(pinned));
    };
    // Decode exactly two unsigned millisecond bounds. The ordinary insert
    // validates start < end, refuses an end beyond a known asset duration,
    // and applies its normal track/ripple rules; no source file is opened.
    let range: [u64; 2] = serde_json::from_value(range.clone())
        .map_err(|_| replay_corrupt(op, "insert source range in added-clip effect is malformed"))?;
    if let (Some(length), Some(at)) = (
        range[1].checked_sub(range[0]),
        args.get("at_ms").and_then(Value::as_u64),
    ) {
        if project.duration_ms().max(at).checked_add(length).is_none() {
            return Err(replay_corrupt(
                op,
                "insert source range in added-clip effect overflows the timeline",
            ));
        }
    }
    let mut args = args.clone();
    args["src_range_ms"] = json!(range);
    replay_edit(project, verb, &args, Some(pinned))
}

// A background probe can finish after the import record was written. Reuse
// the range actually consumed by this replacement when replay has no probe.
// Never infer a duration for the whole asset or change the saved arguments.
fn replacement_end(
    project: &Project,
    op: &OpRecord,
    args: &Value,
) -> Result<Option<u64>, CutError> {
    let (Some(clip), Some(asset)) = (
        args.get("clip").and_then(Value::as_str),
        args.get("asset").and_then(Value::as_str),
    ) else {
        return Ok(None);
    };
    if project
        .assets
        .get(asset)
        .and_then(|a| a.probe.as_ref())
        .and_then(|p| p.get("duration_ms"))
        .and_then(Value::as_u64)
        .is_some()
    {
        return Ok(None);
    }
    let Some((track, _)) = project.find_clip(clip) else {
        return Ok(None);
    };
    let mut ranges = op
        .effects
        .iter()
        .filter(|e| {
            e.track.as_deref() == Some(track)
                && e.detail.get("clip").and_then(Value::as_str) == Some(clip)
                && e.detail.get("asset").and_then(Value::as_str) == Some(asset)
        })
        .filter_map(|e| e.detail.get("new_src_ms"));
    let Some(range) = ranges.next() else {
        return Ok(None);
    };
    let [start, end]: [u64; 2] = serde_json::from_value(range.clone())
        .map_err(|_| replay_corrupt(op, "malformed replacement source range"))?;
    if ranges.next().is_some()
        || start >= end
        || start
            != args
                .get("source_in_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0)
    {
        return Err(replay_corrupt(op, "inconsistent replacement source range"));
    }
    Ok(Some(end))
}

#[cfg(test)]
mod tests {
    #[test]
    fn replace_replays_after_background_probe_without_reopening_media() {
        use crate::{rebuild_from_log, Actor, Asset, ProjectStore};
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let mut store = ProjectStore::create(dir.path(), "probe", None).unwrap();
        for id in ["a1", "a2"] {
            let asset: Asset = serde_json::from_value(json!({
                "path": format!("/fixture/{id}.mp4"),
                "hash": format!("sha256:{id}")
            }))
            .unwrap();
            store
                .record_import(None, asset, Actor::system(), None)
                .unwrap();
        }
        store
            .apply(
                "edit.insert",
                json!({
                    "track":"v1", "at_ms":0, "asset":"a1", "src_range_ms":[0,6000]
                }),
                Actor::system(),
                None,
            )
            .unwrap();
        // Background probe metadata arrives after media.import was journalled.
        store.project.assets.get_mut("a2").unwrap().probe = Some(json!({"duration_ms": 4000}));
        store
            .apply(
                "edit.replace",
                json!({
                    "clip":"c1", "asset":"a2", "source_in_ms":250, "source_out_ms":null
                }),
                Actor::system(),
                None,
            )
            .unwrap();
        let mut ops = store.log.read_all().unwrap();
        let expected = store.project.tracks.clone();
        assert_eq!(rebuild_from_log(&ops).unwrap().tracks, expected);
        store
            .apply(
                "edit.ripple_delete",
                json!({
                    "track":"v1", "range_ms":[1000,2000], "ripple":true
                }),
                Actor::system(),
                None,
            )
            .unwrap();
        store.undo(Actor::system()).unwrap();
        assert_eq!(store.project.tracks, expected);
        let saved = store.dir.clone();
        drop(store);
        assert_eq!(ProjectStore::open(&saved).unwrap().project.tracks, expected);

        let last = ops.len() - 1;
        ops[last].effects[0].detail["clip"] = json!("c9");
        assert!(rebuild_from_log(&ops).is_err());
        ops[last].effects[0].detail["clip"] = json!("c1");
        ops[last].effects[0].detail["new_src_ms"] = json!([0, 4000]);
        assert!(rebuild_from_log(&ops).is_err());
        ops[last].effects[0].detail["new_src_ms"] = json!([250, "end"]);
        assert!(rebuild_from_log(&ops).is_err());
    }
}
