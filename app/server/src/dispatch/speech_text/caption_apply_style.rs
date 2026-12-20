//! Apply a saved caption look to current clips in one undoable edit.

use super::*;

/// captions.apply_style{name, ref? or track?} — apply a preset (user gallery first, then
/// the built-in catalog). The concrete style is recorded in a replayable,
/// undoable operation independent of the preset's continued existence.
/// `ref` targets one project style key. `track` targets one caption track.
/// With neither, restyle every referenced key and attach unstyled
/// captions to one new key in a single undoable timeline operation.
pub(in crate::dispatch) async fn captions_apply_style(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        name: String,
        #[serde(rename = "ref")]
        style_ref: Option<String>,
        track: Option<String>,
    }
    let a: Args = parse_args(args.clone())?;
    if a.style_ref.is_some() && a.track.is_some() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "choose a style key or caption track",
            "ref and track cannot be used together",
        )
        .with_suggested_action(
            "Send only ref for a style key or only track for a caption track.",
        ));
    }
    let rationale = args
        .get("rationale")
        .and_then(|r| r.as_str())
        .map(String::from)
        .unwrap_or_else(|| format!("apply caption look '{}'", a.name));
    // Resolve the preset under a read lock; apply after.
    let style = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let style = store
            .project
            .caption_style_presets
            .iter()
            .find(|p| p.name == a.name)
            .map(|p| p.style.clone())
            .or_else(|| {
                caption_style_builtins()
                    .into_iter()
                    .find(|(n, _)| *n == a.name)
                    .map(|(_, s)| s)
            })
            .ok_or_else(|| {
                CutError::new(
                    error_codes::NOT_FOUND,
                    format!("no caption style preset '{}'", a.name),
                    "the named look is absent from saved and built-in caption styles",
                )
                .with_suggested_action(format!(
                    "Choose a look shown by captions.list_styles instead of '{}'.",
                    a.name
                ))
            })?;
        style
    };
    cut_media::ffmpeg::escape::ass_field("font", &style.font)?;
    if let Some(r) = a.style_ref {
        let res = captions_set_style(
            state,
            json!({"ref": r, "style": style, "rationale": rationale}),
            actor,
        )
        .await?;
        return Ok(VerbResult::ok_with_ops(
            json!({"applied": a.name, "refs_updated": [r], "style": style}),
            res.op_ids.unwrap_or_default(),
        ));
    }
    let mut guard = state.project.write().await;
    let store = guard.as_mut().ok_or_else(no_project)?;
    let mut tracks = store.project.tracks.clone();
    if let Some(target) = &a.track {
        let selected = tracks
            .iter()
            .find(|t| &t.id == target && t.kind == cut_core::TrackKind::Caption)
            .ok_or_else(|| {
                CutError::new(
                    error_codes::NOT_FOUND,
                    "caption track not found",
                    "the selected caption track is absent",
                )
                .with_suggested_action("Choose a current caption track from project.state.")
            })?;
        if !selected
            .clips
            .iter()
            .any(|clip| matches!(clip, cut_core::Clip::Caption(_)))
        {
            return Err(CutError::new(
                error_codes::NOT_FOUND,
                "no captions on this track",
                "the selected caption track has no clips",
            )
            .with_suggested_action("Generate or import captions on this track first."));
        }
        let previous_keys: std::collections::BTreeSet<String> = selected
            .clips
            .iter()
            .filter_map(|clip| match clip {
                cut_core::Clip::Caption(caption) => caption.style_ref.clone(),
                _ => None,
            })
            .collect();
        // A key used only by this track can be updated in place. A shared key
        // must be forked so other caption tracks keep their current look.
        let exclusive = (previous_keys.len() == 1).then(|| previous_keys.iter().next().unwrap())
            .filter(|key| !tracks.iter().filter(|track| track.id != *target)
                .flat_map(|track| &track.clips).any(|clip|
                    matches!(clip, cut_core::Clip::Caption(caption) if caption.style_ref.as_deref() == Some(key.as_str())))
                && !store.project.nests.iter().flat_map(|nest| &nest.tracks)
                    .flat_map(|track| &track.clips).any(|clip|
                        matches!(clip, cut_core::Clip::Caption(caption) if caption.style_ref.as_deref() == Some(key.as_str()))));
        let key = exclusive.cloned().unwrap_or_else(|| {
            let mut key = "captions_track_style".to_string();
            let mut suffix = 2;
            while store.project.caption_styles.contains_key(&key)
                || tracks.iter().flat_map(|track| &track.clips).any(|clip|
                    matches!(clip, cut_core::Clip::Caption(caption) if caption.style_ref.as_deref() == Some(key.as_str())))
                || store.project.nests.iter().flat_map(|nest| &nest.tracks)
                    .flat_map(|track| &track.clips).any(|clip|
                        matches!(clip, cut_core::Clip::Caption(caption) if caption.style_ref.as_deref() == Some(key.as_str()))) {
                key = format!("captions_track_style_{suffix}");
                suffix += 1;
            }
            key
        });
        let selected = tracks
            .iter_mut()
            .find(|t| &t.id == target)
            .expect("validated caption track");
        for clip in &mut selected.clips {
            if let cut_core::Clip::Caption(caption) = clip {
                caption.style_ref = Some(key.clone());
            }
        }
        let mut styles = store.project.caption_styles.clone();
        styles.insert(key.clone(), style.clone());
        // Keep old keys available for reuse. A generated-looking name
        // alone does not distinguish an automatic key from a user's own.
        let steps = vec![InverseOp {
            verb: "edit._set_timeline".into(),
            args: json!({
                "tracks": tracks, "markers": store.project.markers, "caption_styles": styles,
            }),
        }];
        let op = guard_call("captions.apply_style", || {
            store.apply_lowered(
                "captions.apply_style",
                args,
                actor,
                Some(rationale),
                steps,
                vec![effect(Some(target), json!({"refs_updated": [key]}))],
            )
        })?;
        let id = op.op_id.clone();
        state.events.publish(Event::OpApplied { op });
        return Ok(VerbResult::ok_with_ops(
            json!({"applied": a.name, "refs_updated": [key], "style": style}),
            vec![id],
        ));
    }
    let mut refs = std::collections::BTreeSet::new();
    let mut unstyled = false;
    for track in tracks
        .iter()
        .filter(|t| t.kind == cut_core::TrackKind::Caption)
    {
        for clip in &track.clips {
            if let cut_core::Clip::Caption(caption) = clip {
                if let Some(r) = &caption.style_ref {
                    refs.insert(r.clone());
                } else {
                    unstyled = true;
                }
            }
        }
    }
    if refs.is_empty() && !unstyled {
        return Err(CutError::new(
            error_codes::NOT_FOUND,
            "no caption clips to style",
            "this project has no caption clips",
        )
        .with_suggested_action("Generate or import captions before applying a preset."));
    }
    if unstyled {
        let mut candidate = "captions_default".to_string();
        let mut suffix = 2;
        while store.project.caption_styles.contains_key(&candidate) || refs.contains(&candidate) {
            candidate = format!("captions_default_{suffix}");
            suffix += 1;
        }
        for track in tracks
            .iter_mut()
            .filter(|t| t.kind == cut_core::TrackKind::Caption)
        {
            for clip in &mut track.clips {
                if let cut_core::Clip::Caption(caption) = clip {
                    if caption.style_ref.is_none() {
                        caption.style_ref = Some(candidate.clone());
                    }
                }
            }
        }
        refs.insert(candidate);
    }
    let mut styles = store.project.caption_styles.clone();
    for r in &refs {
        cut_media::ffmpeg::escape::ass_field("style name", r)?;
        styles.insert(r.clone(), style.clone());
    }
    cut_media::ffmpeg::escape::ass_field("font", &style.font)?;
    let updated: Vec<String> = refs.into_iter().collect();
    let steps = vec![InverseOp {
        verb: "edit._set_timeline".into(),
        args: json!({
            "tracks": tracks, "markers": store.project.markers, "caption_styles": styles,
        }),
    }];
    let op = guard_call("captions.apply_style", || {
        store.apply_lowered(
            "captions.apply_style",
            args,
            actor,
            Some(rationale),
            steps,
            vec![effect(None, json!({"refs_updated": updated}))],
        )
    })?;
    let op_id = op.op_id.clone();
    state.events.publish(Event::OpApplied { op });
    Ok(VerbResult::ok_with_ops(
        json!({
            "applied": a.name,
            "refs_updated": updated,
            "style": style,
        }),
        vec![op_id],
    ))
}
