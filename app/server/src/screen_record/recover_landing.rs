//! Stage all recovered clips and markers as one durable recording landing.
use super::*;
use crate::screen_record::clip_markers::{
    marker_inputs_with_ids, set_clip_markers_step, MarkerSeed,
};

pub(super) struct Placement {
    asset: String,
    track: String,
    kind: String,
    offset: u64,
    range: Option<[u64; 2]>,
    markers: Vec<MarkerSeed>,
}

impl Placement {
    pub(super) fn new(
        asset: String,
        track: &str,
        kind: &str,
        offset: u64,
        range: Option<[u64; 2]>,
        markers: Vec<MarkerSeed>,
    ) -> Self {
        Self {
            asset,
            track: track.into(),
            kind: kind.into(),
            offset,
            range,
            markers,
        }
    }
}

pub(super) async fn commit(
    state: &AppState,
    actor: &Actor,
    dir: &Path,
    placements: Vec<Placement>,
) -> Result<(Vec<String>, Value, Option<String>), CutError> {
    // Keep the same project active until first-clip format adoption finishes.
    let _transition = state.project_transition.lock().await;
    let mut guard = state.project.write().await;
    let store = guard.as_mut().ok_or_else(|| {
        CutError::new(
            error_codes::NO_PROJECT,
            "no project is open",
            "the project closed while the recording was being recovered",
        )
        .with_suggested_action("Reopen the recording's project and try again.")
    })?;
    crate::request_control::origin::ensure_current_origin(Some(store))?;
    if store.dir != dir {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "another project is open",
            "the project changed while the recording was being recovered",
        )
        .with_suggested_action("Reopen the recording's project and try again."));
    }
    let start = store.project.duration_ms();
    let mut landing = cut_core::RecordingLanding::new(&store.project);
    let mut first_video_probe = None;
    let empty = !store.project.tracks.iter().any(|t| {
        matches!(
            t.kind,
            cut_core::TrackKind::Video | cut_core::TrackKind::Audio
        ) && !t.clips.is_empty()
    });
    let first_audio = if empty {
        store
            .project
            .tracks
            .iter()
            .find(|t| t.kind == cut_core::TrackKind::Audio)
            .map(|t| t.id.clone())
    } else {
        None
    };
    let mut clips = Vec::new();
    for (index, placement) in placements.into_iter().enumerate() {
        if landing.project().track(&placement.track).is_none() {
            landing.apply(
                "edit.add_track",
                json!({"kind": placement.kind, "id": placement.track}),
            )?;
        }
        let duration = landing
            .project()
            .assets
            .get(&placement.asset)
            .and_then(|a| a.probe.as_ref())
            .and_then(|p| p.get("duration_ms"))
            .and_then(Value::as_u64);
        let range = placement
            .range
            .or_else(|| duration.map(|d| [0, d]))
            .ok_or_else(|| {
                CutError::new(
                    error_codes::CONFLICT,
                    "the recording's length is not ready",
                    "the recovered file could not be probed",
                )
                .with_suggested_action("Wait for the import to finish, then recover again.")
            })?;
        if index == 0 && placement.kind == "video" && empty {
            first_video_probe = landing
                .project()
                .assets
                .get(&placement.asset)
                .and_then(|a| a.probe.clone())
                .and_then(|probe| serde_json::from_value::<cut_media::MediaProbe>(probe).ok());
        }
        let first_audio_track = if index == 0
            && placement.kind == "video"
            && landing
                .project()
                .assets
                .get(&placement.asset)
                .and_then(|a| a.probe.as_ref())
                .and_then(|p| p.get("has_audio"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            first_audio.as_deref()
        } else {
            None
        };
        if let Some(track) = first_audio_track {
            landing.apply("edit.insert", json!({"asset": placement.asset, "track": track, "at_ms": 0, "src_range_ms": range, "ripple": false}))?;
        }
        let markers = marker_inputs_with_ids(landing.project(), &placement.markers, 0);
        let effects = landing.apply("edit.insert", json!({"asset": placement.asset, "track": placement.track, "at_ms": start + placement.offset, "src_range_ms": range, "ripple": false}))?;
        let clip = effects
            .iter()
            .find_map(|e| e.detail.get("added_clip").and_then(Value::as_str))
            .ok_or_else(|| {
                CutError::new(
                    error_codes::CONFLICT,
                    "the recording clip was not created",
                    "the insert returned no clip identity",
                )
                .with_suggested_action(
                    "Try recovery again; if it still fails, report this message.",
                )
            })?
            .to_string();
        if !markers.is_empty() {
            let step = set_clip_markers_step(&clip, markers);
            landing.apply(&step.verb, step.args)?;
        }
        clips.push(clip);
    }
    let op = store
        .commit_recording_landing(landing, actor.clone(), Some("Recording added".into()))
        .map_err(|mut error| {
            if error.code == error_codes::IO {
                error.message =
                    "The recovered recording could not be added to the timeline.".into();
                error.cause = "The project could not save the recording edit.".into();
            } else if error.message == "The project data or request could not be read" {
                error.cause = "The recording edit data could not be read.".into();
            }
            error
        })?;
    drop(guard);
    if let Some(op) = op {
        state.events.publish(crate::events::Event::OpApplied { op });
    }
    let (format, warning) = if let Some(probe) = first_video_probe {
        crate::dispatch::adopt_first_clip_format(state, &probe).await
    } else {
        (Value::Null, None)
    };
    Ok((clips, format, warning))
}
