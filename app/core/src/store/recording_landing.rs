//! A finished recording lands on the timeline as ONE replayable history step.
//!
//! The server registers and probes the recording's files first (assets are
//! not timeline edits and stay in Assets, as for every import). It then stages
//! every timeline part of the landing on one copy of the project while it
//! holds the project write lock: the screen clip and its sound, the clip
//! markers, the camera track, clip and look, the take link and the system
//! sound. One `edit.insert` record carries the ordered steps, so one Undo
//! removes the whole recording, one Redo restores it, a failed step commits
//! nothing, and an edit made while the files were prepared stays its own
//! earlier step. Replay applies the recorded steps with the ids the live path
//! allocated (the same model as the camera placement of 0.6.200, whose old
//! records keep replaying through `atomic_camera_placement`).
use super::*;
use crate::types::TrackKind;

const DETAIL: &str = "recording_landing";
/// The only recording operation a landing stages; every other step is an
/// ordinary core edit verb.
const TAKE_LINK: &str = "screen_record.take_link";
/// Every step a recording landing writes, in ONE place: the live `apply`
/// refuses any other verb and replay refuses a saved landing record that
/// carries one, so the writer and the reader cannot drift and a forged record
/// in a received project cannot smuggle another saved edit (for example
/// `edit._set_timeline`) through a recording.
const LANDING_STEP_VERBS: &[&str] = &[
    // The screen clip, its sound, the camera clip and the system sound.
    "edit.insert",
    // The recording's clip markers on the clip they belong to.
    "edit._set_clip_markers",
    // The target video track, the camera track and the system-sound track.
    "edit.add_track",
    // The camera track's visibility (hidden for a camera drawn into the video).
    "edit.track_visible",
    // The camera look: its transform and its held channels.
    "edit.transform",
    "edit.keyframe",
    // The take's editable provenance.
    TAKE_LINK,
];
/// The largest landing writes 16 steps: two screen inserts with two marker
/// sets, a camera track with its visibility, clip, transform and at most four
/// look channels (`recording::camera` allows four), the take link, and a
/// system-sound track, insert and marker set. Clip markers do not add steps
/// (one step carries all of a clip's markers). 64 leaves room for growth and
/// still bounds a forged record far below the journal's byte limits.
const MAX_LANDING_STEPS: usize = 64;

/// The staged timeline part of one recording landing.
pub struct RecordingLanding {
    base: Project,
    next: Project,
    steps: Vec<InverseOp>,
    effects: Vec<OpEffect>,
}

/// Where a staged camera goes and how it looks.
pub struct CameraStaging {
    pub asset_id: String,
    pub track_id: String,
    pub visible: bool,
    /// Timeline start and source length. `None` keeps the camera in Assets
    /// without a zero-length clip.
    pub window: Option<(u64, u64)>,
    pub look: Option<crate::recording::CameraLook>,
}

impl RecordingLanding {
    /// Start staging against the live project. The caller keeps the project
    /// write lock from here until [`ProjectStore::commit_recording_landing`].
    pub fn new(project: &Project) -> Self {
        Self {
            base: project.clone(),
            next: project.clone(),
            steps: Vec::new(),
            effects: Vec::new(),
        }
    }

    /// The staged project, including every step applied so far.
    pub fn project(&self) -> &Project {
        &self.next
    }

    /// Apply one core edit verb, or the take link, to the staged project and
    /// record it for the single history step. Locked tracks refuse here with
    /// the same answer a separate edit gives.
    pub fn apply(&mut self, verb: &str, mut args: Value) -> Result<Vec<OpEffect>, CutError> {
        if !LANDING_STEP_VERBS.contains(&verb) || self.steps.len() >= MAX_LANDING_STEPS {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                format!("'{verb}' cannot be part of a recording landing"),
                format!(
                    "a recording landing stages only {} and at most {MAX_LANDING_STEPS} steps",
                    LANDING_STEP_VERBS.join(", ")
                ),
            )
            .with_suggested_action(
                "Report this message; the recording was not added, and its files stay in its folder.",
            ));
        }
        let effects = if verb == TAKE_LINK {
            crate::recording::apply(&mut self.next, verb, &args)?;
            Vec::new()
        } else {
            apply_live_edit(&mut self.next, verb, &mut args)?
        };
        self.effects.extend(effects.iter().cloned());
        self.steps.push(InverseOp {
            verb: verb.into(),
            args,
        });
        Ok(effects)
    }

    /// Stage the camera track, clip and look. Returns the camera clip, or
    /// `None` when the camera does not overlap the screen clip.
    pub fn place_camera(&mut self, camera: CameraStaging) -> Result<Option<String>, CutError> {
        let Some((start, duration)) = camera.window else {
            return Ok(None);
        };
        if let Some(track) = self.next.track(&camera.track_id) {
            if track.kind != TrackKind::Video || !track.clips.is_empty() {
                return Err(CutError::new(
                    codes::CONFLICT,
                    "camera track is no longer available",
                    "the intended camera track has changed or contains media",
                )
                .with_suggested_action("review the camera track and retry adding the recording"));
            }
        } else {
            self.apply(
                "edit.add_track",
                json!({"kind":"video", "id":camera.track_id}),
            )?;
        }
        if self.next.track(&camera.track_id).map(|track| track.visible) != Some(camera.visible) {
            self.apply(
                "edit.track_visible",
                json!({"track":camera.track_id,"on":camera.visible}),
            )?;
        }
        let inserted = self.apply(
            "edit.insert",
            json!({"asset":camera.asset_id, "track":camera.track_id, "at_ms":start, "src_range_ms":[0,duration], "ripple":false}),
        )?;
        let id = inserted
            .iter()
            .find_map(|effect| effect.detail.get("added_clip").and_then(Value::as_str))
            .ok_or_else(|| {
                CutError::new(
                    codes::CONFLICT,
                    "camera clip was not created",
                    "the placement did not return a clip identity",
                )
                .with_suggested_action("retry adding the recording")
            })?
            .to_string();
        if let Some(look) = camera.look {
            let mut args = serde_json::to_value(&look.transform)?;
            args["clip"] = json!(id);
            self.apply("edit.transform", args)?;
            for keyframe in look.keyframes {
                let mut args = serde_json::to_value(keyframe)?;
                args["clip"] = json!(id);
                self.apply("edit.keyframe", args)?;
            }
        }
        Ok(Some(id))
    }
}

impl ProjectStore {
    /// Commit a staged landing as one history step. A landing that staged no
    /// step commits nothing and returns `None`.
    pub fn commit_recording_landing(
        &mut self,
        landing: RecordingLanding,
        actor: Actor,
        rationale: Option<String>,
    ) -> Result<Option<OpRecord>, CutError> {
        let RecordingLanding {
            base,
            next,
            steps,
            mut effects,
        } = landing;
        if base != self.project {
            return Err(CutError::new(
                codes::CONFLICT,
                "the project changed while the recording was being added",
                "the staged recording no longer matches the open project",
            )
            .with_suggested_action("retry adding the recording"));
        }
        let Some(args) = steps
            .iter()
            .find(|step| step.verb == "edit.insert")
            .or(steps.first())
            .map(|step| step.args.clone())
        else {
            return Ok(None);
        };
        crate::subframe::guard(&self.project, &next, "edit.insert", &args)?;
        effects.push(edit::fx(None, json!({ DETAIL: { "steps": steps } })));
        let op = OpRecord {
            op_id: self.log.next_id()?,
            ts: OpRecord::now_ts(),
            actor,
            verb: "edit.insert".into(),
            args,
            rationale,
            effects,
            inverse: None,
            status: OpStatus::Applied,
        };
        self.commit_staged(next, &op)?;
        Ok(Some(op))
    }
}

pub(super) fn has_detail(op: &OpRecord) -> bool {
    op.effects
        .iter()
        .any(|effect| effect.detail.contains_key(DETAIL))
}

/// Reapply a landing's steps in order, consuming the recorded ids. Only a
/// list of at most [`MAX_LANDING_STEPS`] steps, each one of
/// [`LANDING_STEP_VERBS`], is accepted; anything else fails like any other
/// malformed journal record.
pub(super) fn replay(project: &mut Project, op: &OpRecord) -> Result<(), CutError> {
    let steps = op
        .effects
        .iter()
        .find_map(|effect| effect.detail.get(DETAIL))
        .and_then(|detail| detail.get("steps"))
        .ok_or_else(|| replay_corrupt(op, "recording landing steps are missing"))?;
    let listed = steps
        .as_array()
        .ok_or_else(|| replay_corrupt(op, "recording landing steps are not a list"))?;
    if listed.is_empty() || listed.len() > MAX_LANDING_STEPS {
        return Err(replay_corrupt(
            op,
            format!(
                "a recording landing has {} steps; it must have 1 to {MAX_LANDING_STEPS}",
                listed.len()
            ),
        ));
    }
    let steps: Vec<InverseOp> = serde_json::from_value(steps.clone()).map_err(|error| {
        replay_corrupt(
            op,
            format!("a recording landing step is malformed: {error}"),
        )
    })?;
    if let Some(step) = steps
        .iter()
        .find(|step| !LANDING_STEP_VERBS.contains(&step.verb.as_str()))
    {
        return Err(replay_corrupt(
            op,
            format!(
                "'{}' is not a step a recording landing writes",
                crate::error::refusal_value(&step.verb, 80)
            ),
        ));
    }
    let mut next = project.clone();
    let mut pinned = crate::rebase::PinnedIds::from_effects(&op.effects);
    for step in steps {
        if step.verb == TAKE_LINK {
            crate::recording::apply_saved(&mut next, &step.verb, &step.args)?;
        } else {
            super::legacy_keyframes::apply_saved_edit_verb_pinned(
                &mut next,
                &step.verb,
                &step.args,
                Some(&mut pinned),
            )?;
        }
    }
    *project = next;
    Ok(())
}

#[cfg(test)]
#[path = "recording_landing_tests.rs"]
mod tests;
