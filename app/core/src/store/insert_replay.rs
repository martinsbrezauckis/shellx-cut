//! Historic inserts may omit the source window in their arguments even though
//! their own added-clip effect records it. Resolve it only during replay; live
//! inserts still require an explicit range or a probed asset duration.
use super::*;

pub(super) fn apply(
    project: &mut Project,
    op: &OpRecord,
    verb: &str,
    args: &Value,
    pinned: &mut crate::rebase::PinnedIds,
) -> Result<Vec<OpEffect>, CutError> {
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
