//! The sentence a person reads when a project's saved history cannot be
//! replayed at open. The Projects panel shows only `message` and
//! `suggested_action` of the engine's error, so the sentence goes there: it
//! names the project's history file and the saved step, and says what to do.
//! The verb name of the step is left out on purpose (interface text must not
//! carry engine verb names); the step id is enough to find it.
use super::*;

const STEP_PREFIX: &str = "saved step ";

/// Replay saved step `index` of `ops` onto `project`. A refusal names the
/// saved step in its `cause`, which the replay of a history prefix also
/// reports to agents.
pub(super) fn replay_step(
    project: &mut Project,
    ops: &[OpRecord],
    index: usize,
) -> Result<(), CutError> {
    super::legacy_keyframes::apply_saved_record(project, &ops[index], &ops[..index]).map_err(
        |mut error| {
            error.cause = format!("{STEP_PREFIX}{}: {}", ops[index].op_id, error.cause);
            error
        },
    )
}

/// Turn a replay refusal into the open refusal: plain message with the file,
/// the specific cause kept, one action a person can take.
pub(super) fn open_refused(dir: &Path, mut error: CutError) -> CutError {
    // Only a failed replay step gets this sentence; any other refusal keeps its own.
    if !error.cause.starts_with(STEP_PREFIX) {
        return error;
    }
    let file = dir.join("ops.jsonl");
    error.message = format!(
        "This project cannot be opened: its history file {} holds a step that is not valid ({})",
        file.display(),
        error.cause.trim_end_matches('.')
    );
    error.suggested_action = Some(
        "Open a backup copy of this project folder, or ask for help with it; do not edit ops.jsonl by hand, which can lose work."
            .into(),
    );
    error
}
