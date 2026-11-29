//! Validation and source-span planning for a reviewed Assemble proposal.

use super::super::*;
use super::binding::{aspect_label, aspect_parts, Materialization};

#[derive(Clone, Debug)]
pub(super) struct SourceSpan {
    pub(super) word_range: [usize; 2],
    pub(super) source_range: [u64; 2],
}
pub(super) fn source_spans(
    words: &[cut_perception::WordSpan],
    selected_ranges: &[[usize; 2]],
    ignores: &[cut_core::TranscriptIgnore],
    asset: &str,
    source_duration: Option<u64>,
) -> Result<Vec<SourceSpan>, CutError> {
    let pad = cut_perception::CUT_ON_WORD_TOLERANCE_MS;
    let mut spans = Vec::new();
    for &[lo, hi] in selected_ranges {
        if lo > hi || hi >= words.len() {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                format!("word_range [{lo},{hi}] is no longer valid for asset '{asset}'"),
                format!("the current transcript has {} words", words.len()),
            )
            .with_suggested_action("review the Assemble plan again before applying it"));
        }
        for [span_lo, span_hi] in split_word_range_by_ignores(ignores, asset, [lo, hi]) {
            let start = words[span_lo].start_ms.saturating_sub(pad);
            let mut end = words[span_hi].end_ms.saturating_add(pad);
            if let Some(duration) = source_duration {
                end = end.min(duration);
            }
            if start >= end {
                return Err(CutError::new(
                    error_codes::INVALID_ARGS,
                    format!("reviewed transcript range [{span_lo},{span_hi}] has no insertable media span"),
                    "the source timing no longer provides a non-empty range",
                )
                .with_suggested_action("review the Assemble plan again before applying it"));
            }
            spans.push(SourceSpan {
                word_range: [span_lo, span_hi],
                source_range: [start, end],
            });
        }
    }
    if spans.is_empty() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "every reviewed transcript range is ignored",
            "all selected words are marked to be skipped",
        ).with_suggested_action("Include at least one selected word range that is not ignored, then review the Assemble plan again."));
    }
    Ok(spans)
}

pub(super) fn destination_track(
    project: &cut_core::Project,
    kind: cut_core::TrackKind,
    label: &str,
) -> Result<String, CutError> {
    let track = project
        .tracks
        .iter()
        .find(|track| track.kind == kind)
        .ok_or_else(|| {
            CutError::new(
                error_codes::NOT_FOUND,
                format!("no {label} track is available for Assemble"),
                "the project has no available destination track of this kind",
            ).with_suggested_action(format!("Call edit.add_track to create a {label} track, then review the Assemble plan again."))
        })?;
    cut_core::locked_track::require_unlocked(track)?;
    Ok(track.id.clone())
}

pub(super) fn ensure_short_geometry(
    project: &cut_core::Project,
    materialization: &Materialization,
) -> Result<(), CutError> {
    let Materialization::Shorts { aspect, .. } = materialization else {
        return Ok(());
    };
    let [required_width, required_height] = aspect_parts(aspect).expect("validated by planner");
    let settings = &project.settings;
    if u64::from(settings.width) * u64::from(required_height)
        != u64::from(settings.height) * u64::from(required_width)
    {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!(
                "project aspect {} does not match the reviewed short aspect {aspect}",
                aspect_label(settings.width, settings.height)
            ),
            "the project width and height have a different aspect from the reviewed short",
        ).with_suggested_action("Call project.format with the reviewed short aspect, then review a new assemble.shorts plan."));
    }
    Ok(())
}

pub(super) fn crop_pixels(source: &cut_core::Asset, crop: [f64; 4]) -> Result<[u32; 4], CutError> {
    let probe = source.probe.as_ref().ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "the reviewed short source has no frame geometry",
            "the source has no saved frame width and height",
        ).with_suggested_action("Call media.probe for the source, then review a new assemble.shorts plan before applying." )
    })?;
    let dimension = |name: &str| {
        probe
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0)
    };
    let (width, height) = match (dimension("width"), dimension("height")) {
        (Some(width), Some(height)) => (width, height),
        _ => {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "the reviewed short source has invalid frame geometry",
                "the saved source width or height is missing or zero",
            ).with_suggested_action("Call media.probe for the source, then review a new assemble.shorts plan before applying."));
        }
    };
    let quantize = |fraction: f64, extent: u32| -> Result<u32, CutError> {
        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "the reviewed crop is not a valid source fraction",
                "a crop value is outside the source frame or is not a number",
            )
            .with_suggested_action(
                "Review a new short plan with crop values between 0 and 1, then apply it.",
            ));
        }
        Ok((fraction * f64::from(extent)).round() as u32)
    };
    let mut x = quantize(crop[0], width)?;
    let mut y = quantize(crop[1], height)?;
    let w = quantize(crop[2], width)?.clamp(1, width);
    let h = quantize(crop[3], height)?.clamp(1, height);
    x = x.min(width - w);
    y = y.min(height - h);
    Ok([x, y, w, h])
}
