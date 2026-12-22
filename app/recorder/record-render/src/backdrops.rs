//! Cache by preset, never by event. A take with thousands of changes uses the
//! same shadow and clip mask and at most one extra layer per framed preset.
use super::Compositor;
use record_core::{Background, EditPlan, StudioBackground};
use tiny_skia::{Color, Mask, Pixmap};

use crate::{card_rect, draw_card_shadow, fill_background, CardRect};

type Layers = (Pixmap, Vec<(StudioBackground, Pixmap)>);

pub(super) fn layers(
    plan: &EditPlan,
    card: CardRect,
    radius: f32,
    bg_frame: Option<&Pixmap>,
) -> record_core::Result<Layers> {
    let (out_w, out_h) = plan.checked_output_size()?;
    let cover = matches!(plan.reframe, record_core::Reframe::Aspect { .. });
    let paint = |background: &Background| -> record_core::Result<Pixmap> {
        let mut base = Pixmap::new(out_w, out_h).ok_or_else(|| {
            record_core::RecordError::new(
                record_core::error_codes::INVALID_ARGS,
                "invalid edit plan",
                "unable to allocate derived output pixmap",
            )
        })?;
        match (background, bg_frame) {
            (record_core::Background::BlurScreen { .. }, Some(frame)) => {
                crate::fill_blur_bg(&mut base, frame)
            }
            _ => fill_background(&mut base, background),
        }
        if plan.frame.enabled && !cover {
            if let Some(sh) = &plan.frame.shadow {
                draw_card_shadow(&mut base, &card, radius, sh);
            }
        }

        Ok(base)
    };
    let base = paint(&plan.background)?;
    let mut extra = Vec::new();
    for key in &plan.background_timeline {
        if key.style == StudioBackground::None || extra.iter().any(|(s, _)| *s == key.style) {
            continue;
        }
        let bg = key.style.background();
        if bg != plan.background {
            extra.push((key.style, paint(&bg)?));
        }
    }
    Ok((base, extra))
}

impl Compositor<'_> {
    pub(super) fn backdrop_at(&self, t_ms: u64) -> (CardRect, Option<&Mask>, Pixmap) {
        let plan = self.plan;
        let style = plan.studio_background_at(t_ms);
        let mut card = self.card;
        let mut mask = self.mask.as_ref();
        let out = match style {
            Some(StudioBackground::None) => {
                // Full bleed only during this interval. Keep the aspect crop
                // for a reframed take and restore decorations on the next key.
                if matches!(plan.reframe, record_core::Reframe::None) {
                    card = card_rect(self.out_w, self.out_h, plan.source_w, plan.source_h, 0.0);
                }
                mask = None;
                let mut bare = self.base.clone();
                bare.fill(Color::TRANSPARENT);
                bare
            }
            Some(active) => self
                .backgrounds
                .iter()
                .find(|(preset, _)| *preset == active)
                .map_or(&self.base, |(_, layer)| layer)
                .clone(),
            None => self.base.clone(),
        };

        (card, mask, out)
    }
}
