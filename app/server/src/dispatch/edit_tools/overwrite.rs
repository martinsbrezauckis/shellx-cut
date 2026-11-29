//! overwrite.rs — source-window resolution for one atomic no-ripple overwrite.

use super::*;

/// `edit.overwrite` fills `[at_ms, at_ms + source_duration)` on the explicit
/// video and/or audio destinations. Unlike insert, it removes material under
/// that interval and never shifts material after it; both destinations commit
/// together as one durable core operation.
pub(in crate::dispatch) async fn edit_overwrite(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)] // rationale/group_id are recorded by commit_core
    struct Args {
        asset: String,
        at_ms: u64,
        video_track: Option<String>,
        audio_track: Option<String>,
        #[serde(default)]
        create_video_track: bool,
        #[serde(default)]
        create_audio_track: bool,
        src_range_ms: Option<[u64; 2]>,
        source_in_ms: Option<u64>,
        source_out_ms: Option<u64>,
        duration_ms: Option<u64>,
        rationale: Option<String>,
        group_id: Option<String>,
    }
    let a: Args = parse_args(args.clone())?;
    let wants_video = a.video_track.is_some() || a.create_video_track;
    let wants_audio = a.audio_track.is_some() || a.create_audio_track;
    if !wants_video && !wants_audio {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "edit.overwrite needs video_track, audio_track, or both",
            "no destination track was selected or requested",
        ).with_suggested_action("Pass video_track or audio_track from project.state, or set create_video_track or create_audio_track to true in edit.overwrite."));
    }
    let supplied_range = match (a.src_range_ms, a.source_in_ms, a.source_out_ms) {
        (Some(_), Some(_), _) | (Some(_), _, Some(_)) => return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "pass src_range_ms or source_in_ms/source_out_ms, not both",
            "the two forms name the same source window",
        )
        .with_suggested_action(
            "Pass only src_range_ms, or only source_in_ms and source_out_ms, to edit.overwrite.",
        )),
        (Some(range), None, None) => Some(range),
        (None, Some(_), None) | (None, None, Some(_)) => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "source_in_ms and source_out_ms must be supplied together",
                "only one source time mark was supplied",
            )
            .with_suggested_action(
                "Pass both source_in_ms and source_out_ms, or pass src_range_ms to edit.overwrite.",
            ))
        }
        (None, Some(source_in_ms), Some(source_out_ms)) => Some([source_in_ms, source_out_ms]),
        (None, None, None) => None,
    };

    let normalized_range = {
        let guard = state.project.read().await;
        let store = guard.as_ref().ok_or_else(no_project)?;
        let project = &store.project;
        validate_destinations(project, a.video_track.as_deref(), a.audio_track.as_deref())?;
        let source = project.assets.get(&a.asset).ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                format!("no asset '{}' in the project", a.asset),
                "the asset id is absent from the open project",
            )
            .with_suggested_action(
                "Import the source with media.import, then pass its asset id to edit.overwrite.",
            )
        })?;
        let probe = source.probe.as_ref();
        let kind = probe
            .and_then(|p| p.get("kind"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let duration = probe
            .and_then(|p| p.get("duration_ms"))
            .and_then(Value::as_u64);

        if kind == "image" {
            if wants_audio {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    format!(
                        "asset '{}' is a still image and has no audio stream",
                        a.asset
                    ),
                    "a still image has no audio to place on an audio track",
                )
                .with_suggested_action(
                    "Pass only video_track or create_video_track to edit.overwrite for this image.",
                ));
            }
            if supplied_range.is_some() {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    "a still-image overwrite uses duration_ms, not source marks",
                    "a still image has no source time range",
                ).with_suggested_action("Omit src_range_ms and source_in_ms/source_out_ms; pass duration_ms for the timeline slot in edit.overwrite."));
            }
            let duration_ms = a.duration_ms.ok_or_else(|| {
                CutError::new(
                    error_codes::INVALID_ARGS,
                    "a still-image overwrite needs duration_ms",
                    "a still image has no natural duration",
                ).with_suggested_action("Pass duration_ms for the timeline slot this image should replace in edit.overwrite.")
            })?;
            if duration_ms == 0 {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    "duration_ms must be greater than zero",
                    "the requested replacement duration is zero",
                )
                .with_suggested_action(
                    "Pass a duration_ms greater than zero for the still image overwrite.",
                ));
            }
            [0, duration_ms]
        } else {
            if a.duration_ms.is_some() {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    "duration_ms is only valid for still-image assets",
                    "this source has its own time range rather than a still-image duration",
                ).with_suggested_action("Omit duration_ms and pass source_in_ms/source_out_ms or src_range_ms to edit.overwrite."));
            }
            if kind == "audio" && wants_video {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    format!(
                        "audio-only asset '{}' cannot overwrite a video track",
                        a.asset
                    ),
                    "the selected source contains audio but no video",
                ).with_suggested_action("Pass audio_track only to edit.overwrite, or choose a video source from project.state."));
            }
            if wants_audio
                && probe
                    .and_then(|p| p.get("has_audio"))
                    .and_then(Value::as_bool)
                    == Some(false)
            {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    format!("asset '{}' has no audio stream", a.asset),
                    "the selected source has no audio stream",
                ).with_suggested_action("Pass video_track only to edit.overwrite, or choose a source with audio from project.state."));
            }
            match supplied_range {
                Some(range) => range,
                None => {
                    let duration_ms = duration.ok_or_else(|| {
                        CutError::new(
                            error_codes::INVALID_ARGS,
                            format!("asset '{}' has no probe duration", a.asset),
                            "the source has no checked duration for a whole-source overwrite",
                        ).with_suggested_action("Pass source_in_ms/source_out_ms or src_range_ms explicitly to edit.overwrite, or wait for the import job in jobs.status to finish.")
                    })?;
                    [0, duration_ms]
                }
            }
        }
    };
    if normalized_range[0] >= normalized_range[1] {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!(
                "source range [{}, {}) is empty or inverted",
                normalized_range[0], normalized_range[1]
            ),
            "the source range has no playable length",
        ).with_suggested_action("Pass source_out_ms greater than source_in_ms, or a nonempty src_range_ms, to edit.overwrite."));
    }

    // The durable operation always records the normalized source range. This
    // makes replay independent of a later probe refresh or Source Monitor state.
    let mut committed_args = args;
    let map = committed_args
        .as_object_mut()
        .expect("input schema accepts only object arguments");
    map.insert("src_range_ms".into(), json!(normalized_range));
    map.remove("source_in_ms");
    map.remove("source_out_ms");
    map.remove("duration_ms");
    // Creation and replacement share one staged project and one undo record.
    // Lowered steps are durable, so replay never has to guess destination ids.
    let op = {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().ok_or_else(no_project)?;
        let video_markers = if wants_video {
            crate::screen_record::clip_markers::resolve_markers_for_asset(
                Some(&store.dir),
                &store.project,
                &a.asset,
            )
        } else {
            Vec::new()
        };
        if !a.create_video_track && !a.create_audio_track && video_markers.is_empty() {
            drop(guard);
            return commit_core(state, "edit.overwrite", committed_args, actor).await;
        }
        let mut steps = Vec::new();
        for (existing, create, kind, field, create_field) in [
            (
                a.video_track.as_deref(),
                a.create_video_track,
                cut_core::TrackKind::Video,
                "video_track",
                "create_video_track",
            ),
            (
                a.audio_track.as_deref(),
                a.create_audio_track,
                cut_core::TrackKind::Audio,
                "audio_track",
                "create_audio_track",
            ),
        ] {
            if existing.is_none() && !create {
                continue;
            }
            let (id, created) = super::linked_insert::resolve_destination(
                &store.project,
                existing,
                create,
                kind,
                field,
                create_field,
            )?;
            if created {
                steps.push(InverseOp {
                    verb: "edit.add_track".into(),
                    args: json!({"kind": if kind == cut_core::TrackKind::Video { "video" } else { "audio" }, "id": id}),
                });
            }
            committed_args[field] = json!(id);
        }
        steps.push(InverseOp {
            verb: "edit.overwrite".into(),
            args: committed_args.clone(),
        });
        if !video_markers.is_empty() {
            let video_clip_id = cut_core::edit::new_clip_id(&store.project);
            let with_ids = crate::screen_record::clip_markers::marker_inputs_with_ids(
                &store.project,
                &video_markers,
                0,
            );
            steps.push(crate::screen_record::clip_markers::set_clip_markers_step(
                &video_clip_id,
                with_ids,
            ));
        }
        guard_call("edit.overwrite", || {
            store.apply_lowered(
                "edit.overwrite",
                committed_args,
                actor,
                a.rationale,
                steps,
                vec![],
            )
        })?
    };
    let result = shape_core_result("edit.overwrite", &op, false);
    let op_id = op.op_id.clone();
    state.events.publish(Event::OpApplied { op });
    Ok(VerbResult::ok_with_ops(result, vec![op_id]))
}

fn validate_destinations(
    project: &cut_core::Project,
    video_track: Option<&str>,
    audio_track: Option<&str>,
) -> Result<(), CutError> {
    for (track_id, expected_kind, field) in [
        (video_track, cut_core::TrackKind::Video, "video_track"),
        (audio_track, cut_core::TrackKind::Audio, "audio_track"),
    ] {
        let Some(track_id) = track_id else {
            continue;
        };
        let actual = project.track(track_id).ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                format!("no track '{track_id}'"),
                format!("the track named in {field} is absent from the project"),
            )
            .with_suggested_action(format!(
                "Choose an existing {expected_kind:?} track from project.state for {field}."
            ))
        })?;
        if actual.kind != expected_kind {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!("track '{track_id}' is not a {expected_kind:?} track"),
                "the supplied track has a different kind than this field allows",
            )
            .with_suggested_action(format!(
                "Pass a matching track id from project.state in {field} to edit.overwrite."
            )));
        }
    }
    Ok(())
}
