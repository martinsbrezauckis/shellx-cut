//! Translate already-correlated parent-frame input into the saved Linux area.

use crate::CaptureRegion;
use record_core::{
    ClickPositionQuality, ClickSample, CursorCoordinateSource, CursorCorrelation, CursorSample,
    ScrollSample,
};

pub(crate) fn region_parent_dimensions(region: Option<CaptureRegion>) -> Option<(u32, u32)> {
    region.map(|region| {
        let (_, _, _, _, width, height) = region.native_parts();
        (width, height)
    })
}

/// Coordinates are parent-stream pixels here, after Wayland metadata correlation
/// or the X11 compositor/global transform. Keys have no spatial coordinate and
/// continue through the shared key-capture and pause policy unchanged.
pub(crate) fn crop_input(
    region: CaptureRegion,
    output_size: (u32, u32),
    cursor: &mut Vec<CursorSample>,
    clicks: &mut Vec<ClickSample>,
    scrolls: &mut Vec<ScrollSample>,
    correlation: &mut CursorCorrelation,
) {
    // Evdev accumulates relative movement without an origin in the selected
    // PipeWire stream. A coincidental numeric match with the crop is not proof
    // of a position there. PipeWire metadata binds cursor and validated clicks,
    // but its correlated scroll samples still come from evdev.
    let omitted = match correlation.source {
        CursorCoordinateSource::WaylandEvdevRelative => {
            let had_positions = !cursor.is_empty() || !scrolls.is_empty();
            cursor.clear();
            scrolls.clear();
            had_positions.then_some(
                "relative cursor and scroll positions were omitted because they are not bound to the shared display",
            )
        }
        CursorCoordinateSource::WaylandPipewireMetadata => {
            let had_positions = !scrolls.is_empty();
            scrolls.clear();
            had_positions.then_some(
                "relative scroll positions were omitted because they are not bound to the shared display",
            )
        }
        _ => None,
    };
    if let Some(reason) = omitted {
        match correlation.detail.as_mut() {
            Some(detail) => {
                detail.push_str("; ");
                detail.push_str(reason);
            }
            None => correlation.detail = Some(reason.into()),
        }
    }
    let (left, top, width, height, _, _) = region.native_parts();
    let point = |x: f64, y: f64| -> Option<(f64, f64)> {
        let (x, y) = (x - f64::from(left), y - f64::from(top));
        (x.is_finite()
            && y.is_finite()
            && (0.0..f64::from(width)).contains(&x)
            && (0.0..f64::from(height)).contains(&y))
        .then_some((
            x * f64::from(output_size.0) / f64::from(width),
            y * f64::from(output_size.1) / f64::from(height),
        ))
    };
    cursor.retain_mut(|sample| {
        let Some((x, y)) = point(sample.x, sample.y) else {
            return false;
        };
        (sample.x, sample.y) = (x, y);
        true
    });
    scrolls.retain_mut(|sample| {
        let Some((x, y)) = point(sample.x, sample.y) else {
            return false;
        };
        (sample.x, sample.y) = (x, y);
        true
    });
    clicks.retain_mut(|sample| {
        if !matches!(
            sample.position_quality,
            ClickPositionQuality::Exact | ClickPositionQuality::Held
        ) {
            return false;
        }
        let Some((x, y)) = point(sample.x, sample.y) else {
            return false;
        };
        (sample.x, sample.y) = (x, y);
        true
    });
    correlation.exact_clicks = clicks
        .iter()
        .filter(|s| s.position_quality == ClickPositionQuality::Exact)
        .count()
        .try_into()
        .unwrap_or(u32::MAX);
    correlation.held_clicks = clicks
        .iter()
        .filter(|s| s.position_quality == ClickPositionQuality::Held)
        .count()
        .try_into()
        .unwrap_or(u32::MAX);
    correlation.approximate_clicks = 0;
    correlation.unavailable_clicks = 0;
}
