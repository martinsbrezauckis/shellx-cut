//! Optional square overlay appearance; omitted defaults preserve old project bytes.
use crate::{error_codes, ClipTransform, CutError};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayShape {
    #[default]
    Rect,
    Circle,
    Rounded,
}

impl OverlayShape {
    pub fn is_rect(&self) -> bool {
        *self == Self::Rect
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverlayRing {
    /// Width as a fraction of the bubble width; recorder look: 0.02 (min 2px).
    pub width: f64,
    /// CSS hex RGB or RGBA; recorder look: #ffffffe6.
    pub colour: String,
}

impl ClipTransform {
    pub(crate) fn validate_shape_track(
        &self,
        project: &crate::Project,
        track_id: &str,
    ) -> Result<(), CutError> {
        if !self.shape.is_rect()
            && project
                .tracks
                .iter()
                .find(|t| t.kind == crate::TrackKind::Video && !t.clips.is_empty())
                .is_some_and(|t| t.id == track_id)
        {
            return Err(CutError::new(error_codes::INVALID_ARGS, "shape applies only to overlay video clips", "this clip is on the base video track")
                .with_suggested_action("add a video track above the base and place the clip there, then set its shape with edit.transform"));
        }
        Ok(())
    }

    pub(crate) fn validate_shape(&self) -> Result<(), CutError> {
        if self.radius.is_some_and(|r| {
            self.shape != OverlayShape::Rounded || !r.is_finite() || !(0.0..=0.5).contains(&r)
        }) {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "radius requires shape rounded and must be within [0, 0.5]",
                "radius is a fraction of the square bubble width",
            )
            .with_suggested_action("set shape to rounded and radius between 0 and 0.5 in edit.transform, or omit radius"));
        }
        if let Some(ring) = &self.ring {
            let colour = ring.colour.strip_prefix('#').unwrap_or("");
            if self.shape.is_rect()
                || !ring.width.is_finite()
                || !(0.0 < ring.width && ring.width <= 0.25)
                || !matches!(colour.len(), 6 | 8)
                || !colour.bytes().all(|b| b.is_ascii_hexdigit())
            {
                // The sentences say "color"; the field itself keeps its shipped name `colour`, so the action names it exactly.
                return Err(CutError::new(error_codes::INVALID_ARGS,
                    "ring requires circle or rounded, width in (0, 0.25], and color #RRGGBB or #RRGGBBAA",
                    "the ring shape, width, or color is outside its allowed range")
                .with_suggested_action("set shape to circle or rounded, ring.width above 0 and at most 0.25, and ring.colour (the field keeps this spelling) to #RRGGBB or #RRGGBBAA in edit.transform"));
            }
        }
        Ok(())
    }
}
