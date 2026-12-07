use std::path::Path;

use super::limits::{layer_visible_bounds, parse_hex_color};
use super::{
    frame_count, interpolate, present_or_default, rasterize, rasterize_png, validate_with_limits,
    xml_escape, LayerContent, TextAlign, TitleError, TitleLayer, TitleLimits, TitleSpec,
};

enum PreparedPaint {
    Rect {
        fill: String,
    },
    Text {
        fill: String,
        font_family_escaped: String,
    },
    StrokeFill {
        attrs: String,
    },
    Color {
        hex: String,
    },
}

struct PreparedLayer {
    visible_bounds: Option<(f64, f64)>,
    paint: PreparedPaint,
}

/// A validated, precomputed [`TitleSpec`] ready for multi-frame rendering without
/// re-validating layer text, re-parsing colors, or re-resolving fonts per frame.
pub struct PreparedTitle<'a> {
    spec: &'a TitleSpec,
    total_frames: u32,
    layers: Vec<PreparedLayer>,
}

fn fmt_rgb((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn prepare_paint_attrs(
    fill: &Option<String>,
    fill_op: f64,
    stroke: &Option<String>,
    stroke_px: f64,
) -> Result<String, TitleError> {
    let mut out = String::new();
    match fill {
        Some(c) => {
            let col = fmt_rgb(parse_hex_color(c)?);
            out.push_str(&format!(
                "fill=\"{col}\" fill-opacity=\"{:.4}\"",
                fill_op.clamp(0.0, 1.0)
            ));
        }
        None => out.push_str("fill=\"none\""),
    }
    if let Some(c) = stroke {
        if stroke_px > 0.0 {
            let col = fmt_rgb(parse_hex_color(c)?);
            out.push_str(&format!(
                " stroke=\"{col}\" stroke-width=\"{stroke_px:.4}\""
            ));
        }
    }
    Ok(out)
}

fn prepare_layer(layer: &TitleLayer) -> Result<PreparedLayer, TitleError> {
    let visible_bounds = layer_visible_bounds(layer);
    let paint = match &layer.content {
        LayerContent::Rect { color, .. } => PreparedPaint::Rect {
            fill: fmt_rgb(parse_hex_color(color)?),
        },
        LayerContent::Text {
            font_family,
            color,
            weight,
            ..
        } => PreparedPaint::Text {
            fill: fmt_rgb(parse_hex_color(color)?),
            font_family_escaped: xml_escape(&present_or_default(font_family, *weight)),
        },
        LayerContent::StrokeBox {
            fill,
            opacity,
            stroke,
            stroke_px,
            ..
        }
        | LayerContent::Ellipse {
            fill,
            opacity,
            stroke,
            stroke_px,
        } => PreparedPaint::StrokeFill {
            attrs: prepare_paint_attrs(fill, *opacity, stroke, *stroke_px)?,
        },
        LayerContent::Line { color, .. } | LayerContent::Arrow { color, .. } => {
            PreparedPaint::Color {
                hex: fmt_rgb(parse_hex_color(color)?),
            }
        }
    };
    Ok(PreparedLayer {
        visible_bounds,
        paint,
    })
}

impl<'a> PreparedTitle<'a> {
    /// Validate `spec` once under [`TitleLimits::STRICT`] and precompute per-layer invariants.
    pub fn new(spec: &'a TitleSpec) -> Result<Self, TitleError> {
        Self::new_with_limits(spec, &TitleLimits::STRICT)
    }

    /// Validate `spec` once under `limits` and precompute per-layer invariants.
    pub fn new_with_limits(spec: &'a TitleSpec, limits: &TitleLimits) -> Result<Self, TitleError> {
        validate_with_limits(spec, limits)?;
        let total_frames = frame_count(spec);
        let mut layers = Vec::with_capacity(spec.layers.len());
        for layer in &spec.layers {
            layers.push(prepare_layer(layer)?);
        }
        let this = Self {
            spec,
            total_frames,
            layers,
        };
        this.check_draw_budget()?;
        Ok(this)
    }

    /// Text scalars x frames in which each text layer can be visible, summed.
    /// Text length is already bounded by `validate_with_limits`.
    pub(super) fn shaping_work(&self) -> u128 {
        let n = self.total_frames as f64;
        self.spec
            .layers
            .iter()
            .zip(&self.layers)
            .map(|(layer, prep)| {
                let LayerContent::Text { text, .. } = &layer.content else {
                    return 0u128;
                };
                let Some((min_t, max_t)) = prep.visible_bounds else {
                    return 0;
                };
                let frames = (((max_t - min_t).clamp(0.0, 1.0) * n).ceil() as u128 + 1)
                    .min(self.total_frames as u128);
                text.chars().count() as u128 * frames
            })
            .sum()
    }

    fn check_draw_budget(&self) -> Result<(), TitleError> {
        super::limits::validate_draw_budget(self.shaping_work()).map_err(TitleError::Limit)
    }

    fn tnorm_for(&self, frame_idx: u32) -> f64 {
        let idx = frame_idx.min(self.total_frames.saturating_sub(1));
        let t_ms = (idx as u128) * 1000 / (self.spec.fps as u128);
        ((t_ms as f64) / (self.spec.duration_ms as f64)).clamp(0.0, 1.0)
    }

    fn build_svg(&self, tnorm: f64) -> String {
        use std::fmt::Write;
        let (w, h) = (self.spec.width as f64, self.spec.height as f64);
        let mut svg = String::with_capacity(256);
        let _ = write!(
            svg,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\">",
            self.spec.width, self.spec.height, self.spec.width, self.spec.height
        );

        for (layer, prep) in self.spec.layers.iter().zip(&self.layers) {
            let Some((min_t, max_t)) = prep.visible_bounds else {
                continue;
            };
            if tnorm < min_t || tnorm > max_t {
                continue;
            }
            let st = interpolate(layer, self.spec, tnorm);
            let opacity = st.opacity.clamp(0.0, 1.0);
            if opacity < 1e-3 {
                continue;
            }
            let bx = layer.x * w;
            let by = layer.y * h;
            let bw = layer.w * w;
            let bh = layer.h * h;
            let cx = bx + bw / 2.0;
            let cy = by + bh / 2.0;
            let _ = write!(
                svg,
                "<g transform=\"translate({tx:.4},{ty:.4}) translate({cx:.4},{cy:.4}) scale({s:.6}) translate({ncx:.4},{ncy:.4})\" opacity=\"{opacity:.4}\">",
                tx = st.tx_px,
                ty = st.ty_px,
                s = st.scale,
                ncx = -cx,
                ncy = -cy,
            );
            match (&layer.content, &prep.paint) {
                (
                    LayerContent::Rect {
                        opacity: fill_op,
                        radius_px,
                        ..
                    },
                    PreparedPaint::Rect { fill },
                ) => {
                    let _ = write!(
                        svg,
                        "<rect x=\"{bx:.4}\" y=\"{by:.4}\" width=\"{bw:.4}\" height=\"{bh:.4}\" rx=\"{rx:.4}\" fill=\"{fill}\" fill-opacity=\"{fo:.4}\"/>",
                        bw = bw.max(0.0),
                        bh = bh.max(0.0),
                        rx = radius_px.max(0.0),
                        fo = fill_op.clamp(0.0, 1.0),
                    );
                }
                (
                    LayerContent::Text {
                        text,
                        font_px,
                        align,
                        weight,
                        ..
                    },
                    PreparedPaint::Text {
                        fill,
                        font_family_escaped,
                    },
                ) => {
                    let (anchor, tx) = match align {
                        TextAlign::Left => ("start", bx),
                        TextAlign::Center => ("middle", bx + bw / 2.0),
                        TextAlign::Right => ("end", bx + bw),
                    };
                    let ty = by + bh / 2.0;
                    let _ = write!(
                        svg,
                        "<text x=\"{tx:.4}\" y=\"{ty:.4}\" font-family=\"{font_family_escaped}\" font-size=\"{font_px:.4}\" font-weight=\"{weight}\" text-anchor=\"{anchor}\" dominant-baseline=\"central\" fill=\"{fill}\">{}</text>",
                        xml_escape(text)
                    );
                }
                (
                    LayerContent::StrokeBox { radius_px, .. },
                    PreparedPaint::StrokeFill { attrs },
                ) => {
                    let _ = write!(
                        svg,
                        "<rect x=\"{bx:.4}\" y=\"{by:.4}\" width=\"{bw:.4}\" height=\"{bh:.4}\" rx=\"{rx:.4}\" {attrs}/>",
                        bw = bw.max(0.0),
                        bh = bh.max(0.0),
                        rx = radius_px.max(0.0),
                    );
                }
                (LayerContent::Ellipse { .. }, PreparedPaint::StrokeFill { attrs }) => {
                    let _ = write!(
                        svg,
                        "<ellipse cx=\"{cx:.4}\" cy=\"{cy:.4}\" rx=\"{rx:.4}\" ry=\"{ry:.4}\" {attrs}/>",
                        rx = (bw / 2.0).max(0.0),
                        ry = (bh / 2.0).max(0.0),
                    );
                }
                (
                    LayerContent::Line {
                        x1,
                        y1,
                        x2,
                        y2,
                        width_px,
                        ..
                    },
                    PreparedPaint::Color { hex },
                ) => {
                    let _ = write!(
                        svg,
                        "<line x1=\"{:.4}\" y1=\"{:.4}\" x2=\"{:.4}\" y2=\"{:.4}\" stroke=\"{hex}\" stroke-width=\"{width_px:.4}\" stroke-linecap=\"round\"/>",
                        x1 * w,
                        y1 * h,
                        x2 * w,
                        y2 * h,
                    );
                }
                (
                    LayerContent::Arrow {
                        x1,
                        y1,
                        x2,
                        y2,
                        width_px,
                        head_px,
                        ..
                    },
                    PreparedPaint::Color { hex },
                ) => {
                    let (sx, sy, ex, ey) = (x1 * w, y1 * h, x2 * w, y2 * h);
                    let (dx, dy) = (ex - sx, ey - sy);
                    let len = (dx * dx + dy * dy).sqrt().max(1e-6);
                    let (ux, uy) = (dx / len, dy / len);
                    let head = head_px.max(1.0);
                    let (basex, basey) = (ex - ux * head, ey - uy * head);
                    let (perpx, perpy) = (-uy, ux);
                    let hw = head * 0.55;
                    let _ = write!(
                        svg,
                        "<line x1=\"{sx:.4}\" y1=\"{sy:.4}\" x2=\"{basex:.4}\" y2=\"{basey:.4}\" stroke=\"{hex}\" stroke-width=\"{width_px:.4}\" stroke-linecap=\"round\"/><polygon points=\"{ex:.4},{ey:.4} {:.4},{:.4} {:.4},{:.4}\" fill=\"{hex}\"/>",
                        basex + perpx * hw,
                        basey + perpy * hw,
                        basex - perpx * hw,
                        basey - perpy * hw,
                    );
                }
                _ => {}
            }
            svg.push_str("</g>");
        }
        svg.push_str("</svg>");
        svg
    }

    /// Render `frame_idx` to unpremultiplied RGBA8 without re-validating `spec`.
    pub fn render_frame(&self, frame_idx: u32) -> Result<Vec<u8>, TitleError> {
        let svg = self.build_svg(self.tnorm_for(frame_idx));
        rasterize(self.spec.width, self.spec.height, &svg)
    }

    /// Render `frame_idx` to PNG without re-validating `spec`.
    pub fn render_frame_png(&self, frame_idx: u32, out: &Path) -> Result<(), TitleError> {
        let svg = self.build_svg(self.tnorm_for(frame_idx));
        rasterize_png(self.spec.width, self.spec.height, &svg, out)
    }
}
