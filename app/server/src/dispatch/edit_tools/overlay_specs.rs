//! One fold for the Inspector, in-place editing and the portable baseline.
//! Callers validate the split topology and byte budget before folding.
use super::title_shape::{apply_shape_overrides, apply_title_overrides, inherit_split_metadata};
use super::*;
use cut_core::asset_references::PortableOverlay;
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
pub(in crate::dispatch) struct OverlaySpecs {
    pub(in crate::dispatch) titles: BTreeMap<String, Value>,
    pub(in crate::dispatch) shapes: BTreeMap<String, Value>,
    pub(super) kinetic: HashSet<String>,
    movies: BTreeMap<String, String>,
}

// A split can share a movie with its left half. Keep only links to the
// original arguments and patches, never a full settings copy per revision.
struct Revision<'a> {
    asset: Option<&'a str>,
    shape: bool,
    args: &'a Value,
    parent: Option<usize>,
}

#[derive(Default)]
struct OverlayHistory<'a> {
    revisions: Vec<Revision<'a>>,
    current: BTreeMap<String, usize>,
    by_movie: BTreeMap<(&'a str, &'a str), usize>,
}

impl<'a> OverlayHistory<'a> {
    fn record(&mut self, clip: &'a str, revision: Revision<'a>) {
        let index = self.revisions.len();
        if let Some(asset) = revision.asset {
            self.by_movie.insert((clip, asset), index);
        }
        self.revisions.push(revision);
        self.current.insert(clip.into(), index);
    }

    // Navigation appends the resulting timeline for one sequence. Select
    // each restored movie before folding later edits, including a new branch
    // after undo. Other sequences retain their own current settings.
    fn restore(&mut self, timeline: &'a Value) {
        let nested = timeline["nests"].as_array().into_iter().flatten();
        for track in std::iter::once(timeline)
            .chain(nested)
            .filter_map(|sequence| sequence["tracks"].as_array())
            .flatten()
        {
            for clip in track["clips"].as_array().into_iter().flatten() {
                let (Some(id), Some(asset)) = (clip["id"].as_str(), clip["asset"].as_str()) else {
                    continue;
                };
                if let Some(index) = self.by_movie.get(&(id, asset)) {
                    self.current.insert(id.into(), *index);
                } else {
                    self.current.remove(id);
                }
            }
        }
    }

    fn settings(&self, mut index: usize) -> Value {
        let mut patches = Vec::new();
        while let Some(parent) = self.revisions[index].parent {
            patches.push(self.revisions[index].args);
            index = parent;
        }
        let base = &self.revisions[index];
        let mut args = base.args.clone();
        for patch in patches.into_iter().rev() {
            if base.shape {
                apply_shape_overrides(&mut args, patch);
            } else {
                apply_title_overrides(&mut args, patch);
            }
        }
        args
    }
}

fn overlay_movie(op: &OpRecord) -> Option<&str> {
    let steps = op
        .effects
        .iter()
        .find_map(|effect| effect.detail.get("lowered")?.as_array())?;
    steps.iter().find_map(|step| match step["verb"].as_str()? {
        "edit.insert" | "edit.set_asset" => step["args"]["asset"].as_str(),
        _ => None,
    })
}

// A relink keeps the asset ID even when it replaces the movie. Compare the
// last recorded hash with the original so moving it back restores editing.
fn changed_movies(ops: &[OpRecord]) -> HashSet<&str> {
    let mut relinked: BTreeMap<_, _> = ops
        .iter()
        .filter(|op| op.verb == "media.relink")
        .flat_map(|op| &op.effects)
        .filter_map(|effect| {
            Some((
                effect.detail.get("asset_id")?.as_str()?,
                effect.detail.get("hash")?.as_str()?,
            ))
        })
        .collect();
    if relinked.is_empty() {
        return HashSet::new();
    }
    let mut check_original = |id: &str, asset: &Value| {
        if let Some(&hash) = relinked.get(id) {
            if cut_core::store::is_exact_sha256(hash)
                && (asset["hash"] == hash || asset["full_file_digest"] == hash)
            {
                relinked.remove(id);
            }
        }
    };
    for op in ops {
        for effect in &op.effects {
            let detail = &effect.detail;
            match op.verb.as_str() {
                "media.import" => {
                    if let (Some(id), Some(asset)) = (
                        detail.get("asset_id").and_then(Value::as_str),
                        detail.get("asset"),
                    ) {
                        check_original(id, asset);
                    }
                }
                "project.package_create" => {
                    if let Some(assets) =
                        detail.get("project").and_then(|p| p["assets"].as_object())
                    {
                        for (id, asset) in assets {
                            check_original(id, asset);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    relinked.into_keys().collect()
}

impl OverlaySpecs {
    pub(in crate::dispatch) fn fold(ops: &[OpRecord]) -> Self {
        let mut specs = Self::default();
        let mut history = OverlayHistory::default();
        for op in ops {
            match op.verb.as_str() {
                "project.package_create" => {
                    let baseline = op.effects.iter().find(|effect| {
                        effect.detail.get("schema").and_then(Value::as_str)
                            == Some(cut_core::store::PORTABLE_SNAPSHOT_SCHEMA)
                    });
                    if let Some(overlays) = baseline.and_then(|effect| {
                        effect.detail.get("project")?["portable_overlays"].as_object()
                    }) {
                        for (clip, overlay) in overlays {
                            let args = &overlay["args"];
                            history.record(
                                clip,
                                Revision {
                                    asset: overlay["asset"].as_str(),
                                    shape: args.get("shape").is_some(),
                                    args,
                                    parent: None,
                                },
                            );
                        }
                    }
                }
                "title.add" | "edit.add_shape" | "captions.kinetic" => {
                    let Some(clip) = op
                        .effects
                        .iter()
                        .find_map(|effect| effect.detail.get("added_clip")?.as_str())
                    else {
                        continue;
                    };
                    if op.verb == "captions.kinetic" {
                        history.current.remove(clip);
                        specs.kinetic.insert(clip.into());
                    } else {
                        specs.kinetic.remove(clip);
                        history.record(
                            clip,
                            Revision {
                                asset: overlay_movie(op),
                                shape: op.verb == "edit.add_shape",
                                args: &op.args,
                                parent: None,
                            },
                        );
                    }
                }
                "edit.split" => {
                    if let Some((left, right)) = split_effect_ids(op) {
                        history.current.remove(right);
                        specs.kinetic.remove(right);
                        inherit_split_metadata(&mut history.current, op);
                        if let Some(&index) = history.current.get(right) {
                            if let Some(asset) = history.revisions[index].asset {
                                history.by_movie.insert((right, asset), index);
                            }
                        }
                        if specs.kinetic.contains(left) {
                            specs.kinetic.insert(right.into());
                        }
                    }
                }
                "title.update" | "shape.update" => {
                    let Some(clip) = op.args.get("clip").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(&parent) = history.current.get(clip) else {
                        continue;
                    };
                    let shape = op.verb == "shape.update";
                    if history.revisions[parent].shape == shape {
                        history.record(
                            clip,
                            Revision {
                                asset: overlay_movie(op),
                                shape,
                                args: &op.args,
                                parent: Some(parent),
                            },
                        );
                    }
                }
                "project.undo" | "project.redo" | "project.revert" | "edit.restore" => {
                    if let Some(timeline) = op.effects.iter().find_map(|effect| {
                        effect
                            .detail
                            .get("restored_timeline")
                            .or_else(|| effect.detail.get("rebase_new_timeline"))
                    }) {
                        history.restore(timeline);
                    }
                }
                _ => {}
            }
        }
        let changed = changed_movies(ops);
        for (clip, &index) in &history.current {
            let revision = &history.revisions[index];
            if let Some(asset) = revision.asset {
                if changed.contains(asset) {
                    continue;
                }
                specs.movies.insert(clip.clone(), asset.into());
            }
            if revision.shape {
                specs.shapes.insert(clip.clone(), history.settings(index));
            } else if !specs.kinetic.contains(clip) {
                specs.titles.insert(clip.clone(), history.settings(index));
            }
        }
        specs
    }
}

pub(super) fn invalid_settings() -> CutError {
    CutError::new(
        error_codes::INVALID_ARGS,
        "A title or shape has invalid settings.",
        "The project copy requires current, editable overlay settings.",
    )
    .with_suggested_action("Restore the original project or add the title or shape again.")
}

/// Only the typed drawing settings can travel. Omit unset fields, rationale,
/// lowering steps, historical arguments and any unrelated request fields.
pub(super) fn drawing_args(args: &Value, shape: bool) -> Result<Value, CutError> {
    let mut clean = if shape {
        serde_json::from_value::<ShapeArgs>(args.clone()).and_then(serde_json::to_value)
    } else {
        serde_json::from_value::<TitleArgs>(args.clone()).and_then(serde_json::to_value)
    }
    .map_err(|_| invalid_settings())?;
    clean
        .as_object_mut()
        .ok_or_else(invalid_settings)?
        .retain(|_, value| !value.is_null());
    Ok(clean)
}

pub(in crate::dispatch) fn capture_portable_overlays(
    project: &mut cut_core::Project,
    dir: &std::path::Path,
    ops: &[OpRecord],
) -> Result<(), CutError> {
    if !ops
        .iter()
        .any(|op| matches!(op.verb.as_str(), "title.add" | "edit.add_shape"))
        && project.portable_overlays.is_empty()
    {
        return Ok(());
    }
    validate_split_metadata_projection(ops)?;
    let specs = OverlaySpecs::fold(ops);
    let mut live = BTreeMap::new();
    for reference in cut_core::asset_references::all(project) {
        if !reference.primary || !reference.track.id.starts_with("title") {
            continue;
        }
        let clip = &reference.clip.id;
        // A clip ID can be reused after undo. Only send the settings
        // belonging to the actual movie on the live timeline.
        if specs.movies.get(clip).map(String::as_str) != Some(reference.asset) {
            continue;
        }
        let (args, shape) = if let Some(title) = specs.titles.get(clip) {
            (title, false)
        } else if let Some(shape) = specs.shapes.get(clip) {
            (shape, true)
        } else {
            continue;
        };
        let Some(asset) = project.assets.get(reference.asset) else {
            continue;
        };
        if !is_drawn_overlay(dir, &asset.path) && !project.is_portable_overlay(reference.asset) {
            continue;
        }
        live.insert(
            clip.clone(),
            PortableOverlay {
                source_sha256: None,
                asset: reference.asset.into(),
                args: drawing_args(args, shape)?,
            },
        );
    }
    project.portable_overlays = live;
    validate_portable_overlays(project)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_overlay_uses_only_typed_fields_and_rejects_foreign_metadata() {
        let args = json!({
            "text":"C:/a caption chosen by the author","range_ms":[0,1000],
            "rationale":"private", "source_path":"/private/path", "track":"private",
            "params":{"project":{"assets":["private"]}}, "lowered":[{"args":"private"}]
        });
        let clean = drawing_args(&args, false).unwrap();
        assert_eq!(
            clean,
            json!({"text":"C:/a caption chosen by the author","range_ms":[0,1000]})
        );
        let mut project = cut_core::Project::new("copy", Default::default());
        project.portable_overlays.insert(
            "c1".into(),
            PortableOverlay {
                source_sha256: None,
                asset: "a1".into(),
                args,
            },
        );
        assert!(validate_portable_overlays(&project).is_err());
        project.portable_overlays.get_mut("c1").unwrap().args = clean;
        assert!(validate_portable_overlays(&project).is_ok());
        project.portable_overlays.get_mut("c1").unwrap().args["text"] = json!("x".repeat(65536));
        assert!(validate_portable_overlays(&project).is_err());
    }

    async fn call(state: &AppState, verb: &str, args: Value) -> Value {
        let reply = dispatch(state, verb, args, Actor::system()).await;
        assert!(reply.ok, "{verb}: {:?}", reply.error);
        reply.result.unwrap()
    }

    async fn save_folder(state: &AppState, dir: &Path, name: &str) -> PathBuf {
        use crate::jobs::JobState;
        use std::time::Duration;

        let mut args = json!({"destination":dir, "name":name, "format":"folder"});
        let preview = call(state, "project.package_plan", args.clone()).await;
        args["plan_hash"] = preview["plan_hash"].clone();
        let saved = call(state, "project.package_create", args).await;
        let id = saved["job_id"].as_str().unwrap();
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let job = state.jobs.get(id).unwrap();
                match job.state {
                    JobState::Done => break,
                    JobState::Failed => panic!("save failed: {:?}", job.error),
                    _ => tokio::time::sleep(Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .expect("package job completed");
        PathBuf::from(preview["plan"]["target"].as_str().unwrap())
    }

    #[tokio::test]
    async fn portable_overlay_history_uses_restored_title_and_shape_movies() {
        let root = tempfile::tempdir().unwrap();
        let state = AppState::new();
        call(
            &state,
            "project.create",
            json!({
                "name":"working","dir":root.path().join("working.cutproj"),
                "settings":{"width":640,"height":360,"fps":25}
            }),
        )
        .await;
        let title = call(
            &state,
            "title.add",
            json!({
                "text":"Opening","color":"#74f0bf","range_ms":[0,400]
            }),
        )
        .await;
        let shape = call(
            &state,
            "edit.add_shape",
            json!({
                "shape":"rect","text":"Box","fill":"#985533","range_ms":[0,400]
            }),
        )
        .await;
        let t = title["clip_id"].as_str().unwrap();
        let s = shape["clip_id"].as_str().unwrap();
        let updated_title = call(
            &state,
            "title.update",
            json!({
                "clip":t,"text":"PRIVATE TITLE"
            }),
        )
        .await;
        let updated_shape = call(
            &state,
            "shape.update",
            json!({
                "clip":s,"label":"PRIVATE SHAPE","fill":"#123456"
            }),
        )
        .await;

        for _ in 0..2 {
            call(&state, "project.undo", json!({})).await;
        }
        let folder = save_folder(&state, root.path(), "undone").await;
        for file in ["ops.jsonl", "project.json"] {
            let content = std::fs::read_to_string(folder.join(file)).unwrap();
            assert!(!content.contains("PRIVATE"));
        }
        let restored = ProjectStore::open(&folder).unwrap();
        let overlays = &restored.project.portable_overlays;
        assert_eq!(overlays[t].asset, title["asset_id"].as_str().unwrap());
        assert_eq!(overlays[t].args["text"], "Opening");
        assert_eq!(overlays[s].asset, shape["asset_id"].as_str().unwrap());
        assert_eq!(overlays[s].args["text"], "Box");
        assert_eq!(overlays[s].args["fill"], "#985533");

        for _ in 0..2 {
            call(&state, "project.redo", json!({})).await;
        }
        let folder = save_folder(&state, root.path(), "redone").await;
        let redone = ProjectStore::open(&folder).unwrap();
        let overlays = &redone.project.portable_overlays;
        assert_eq!(
            overlays[t].asset,
            updated_title["asset_id"].as_str().unwrap()
        );
        assert_eq!(overlays[t].args["text"], "PRIVATE TITLE");
        assert_eq!(
            overlays[s].asset,
            updated_shape["asset_id"].as_str().unwrap()
        );
        assert_eq!(overlays[s].args["text"], "PRIVATE SHAPE");
        assert_eq!(overlays[s].args["fill"], "#123456");

        // A partial edit on a new branch must inherit the restored text.
        for _ in 0..2 {
            call(&state, "project.undo", json!({})).await;
        }
        call(&state, "title.update", json!({"clip":t,"color":"#224466"})).await;
        let inspected = call(&state, "project.state", json!({})).await;
        let mut clips = inspected["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|track| track["clips"].as_array().unwrap());
        assert_eq!(
            clips.clone().find(|c| c["id"] == t).unwrap()["title_text"],
            "Opening"
        );
        assert_eq!(clips.find(|c| c["id"] == s).unwrap()["shape_label"], "Box");
    }
}
