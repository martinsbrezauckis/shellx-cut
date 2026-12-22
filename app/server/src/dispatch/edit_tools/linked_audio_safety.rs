//! Preflight checks for linked paste and replacement before either half changes.

use super::*;

pub(super) fn require_unlocked_linked_audio(
    project: &cut_core::Project,
    clip: &str,
) -> Result<(), CutError> {
    let track = project
        .find_clip(clip)
        .and_then(|(track_id, _)| project.track(track_id))
        .ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                "Linked audio is missing",
                "The linked audio clip is no longer on the timeline.",
            )
            .with_clip(clip)
            .with_suggested_action("Select the video clip again and retry Replace.")
        })?;
    cut_core::locked_track::require_unlocked(track)
}

pub(super) fn mapped_paste_audio_range(
    video_window: [u64; 2],
    audio_window: [u64; 2],
    selected: [u64; 2],
) -> Result<[u64; 2], CutError> {
    let [start, end] = selected;
    let mapped = (|| {
        let offset = start.checked_sub(video_window[0])?;
        let audio_start = audio_window[0].checked_add(offset)?;
        let audio_end = audio_start.checked_add(end.checked_sub(start)?)?;
        (end <= video_window[1] && audio_end <= audio_window[1]).then_some([audio_start, audio_end])
    })();
    mapped.ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "linked audio does not cover the pasted sub-range",
            "the requested video source window extends beyond the linked pair",
        )
        .with_suggested_action(
            "Choose a sub-range shared by both clips, or paste with link_audio:false.",
        )
    })
}

/// Append `warning` (if any) to an already-successful verb envelope without
/// clobbering warnings the core path already attached.
pub(super) fn append_warning(
    res: VerbResult,
    warning: Option<cut_core::VerbWarning>,
) -> VerbResult {
    match warning {
        None => res,
        Some(w) => {
            let mut warns = res.warnings.clone().unwrap_or_default();
            warns.push(w);
            res.with_warnings(warns)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_audio_uses_its_own_source_offset_and_bounds() {
        let video = [500, 1500];
        let audio = [200, 900];
        assert_eq!(
            mapped_paste_audio_range(video, audio, [800, 1200]).unwrap(),
            [500, 900]
        );
        assert!(mapped_paste_audio_range(video, audio, [800, 1201]).is_err());
        assert!(mapped_paste_audio_range(video, audio, [499, 600]).is_err());
    }

    #[test]
    fn missing_linked_audio_explains_how_to_retry_replace() {
        let project = cut_core::Project::new("edit", Default::default());
        let error = require_unlocked_linked_audio(&project, "missing").unwrap_err();
        assert_eq!(error.code, error_codes::NOT_FOUND);
        assert_eq!(error.clip_id.as_deref(), Some("missing"));
        assert!(error.cause.contains("no longer on the timeline"));
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Select the video clip again and retry Replace.")
        );
    }
}
