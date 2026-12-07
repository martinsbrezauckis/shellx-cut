//! Resource and complexity ceilings for [`super::TitleSpec`].
//!
//! Ceilings are chosen from Cut's existing UI/agent contracts and render cost:
//! - `MAX_TITLE_TEXT_CHARS = 16_000`: far past any legible on-screen title
//!   (a 16,000-character block is thousands of words) and aligned with the
//!   server's 16 KiB single-operation overlay metadata budget so legitimate
//!   long titles succeed everywhere while oversized requests get a clear limit
//!   refusal.
//! - `MAX_TITLE_TOTAL_TEXT_CHARS = 200_000`: covers long caption tracks
//!   while refusing multi-million-char kinetic/template expansions before
//!   string allocation or per-frame render.
//! - `MAX_TITLE_FONT_PX = 512.0`: matches `motion_editable_import`'s
//!   `1.0..=512.0` px ceiling and sits above every preset/template/kinetic
//!   default up to 8K (`7680x4320`, where `title_card` defaults to 475.2 px).
//! - `MAX_TITLE_LAYERS = 10_000`: covers long per-word `captions.kinetic`
//!   overlays (including 20-minute ~3,000-word and up to ~55-minute tracks)
//!   while bounding keyframe evaluation and early pre-clone harvest.
//! - `MAX_TITLE_VISIBLE_LAYERS_PER_FRAME = 128`: caps simultaneous active
//!   layers per frame so overlapping cues or word-pop animations cannot force
//!   thousands of SVG text-shaping passes per frame.

#[path = "title_limits_budget.rs"]
mod budget;
pub(super) use budget::layer_visible_bounds;
pub use budget::{validate_kinetic_spans_visible, validate_template_inputs_with_limits};

use cut_core::{error_codes, CutError};

use super::{TitleError, TitleSpec};

/// Maximum character count allowed in any single title, shape, or caption text layer.
pub const MAX_TITLE_TEXT_CHARS: usize = 16_000;

/// Maximum combined Unicode scalar value count across all text layers of a [`TitleSpec`].
pub const MAX_TITLE_TOTAL_TEXT_CHARS: usize = 200_000;

/// Maximum font size in canvas pixels allowed for a title or shape text layer.
pub const MAX_TITLE_FONT_PX: f64 = 512.0;

/// Maximum number of layers allowed in a single [`TitleSpec`].
pub const MAX_TITLE_LAYERS: usize = 10_000;

/// Maximum number of layers allowed to be visible simultaneously in one frame.
pub const MAX_TITLE_VISIBLE_LAYERS_PER_FRAME: usize = 128;

/// Total text-shaping work one title may cost: the sum over text layers of
/// (text scalars x frames in which the layer can be visible). 500 million
/// scalar-frames is about 100 times a 15,000-character title shown for ten
/// seconds at 30 fps and easily admits realistic 20-minute kinetic captions and
/// 55-minute 100,000-frame titles, while a 16,000-character title shown for
/// ten minutes at 60 fps (576 million) is refused.
pub const MAX_TITLE_SHAPING_WORK: u128 = 500_000_000;

/// Validation ceilings for a [`TitleSpec`] or builder call.
#[derive(Debug, Clone, Copy)]
pub struct TitleLimits {
    pub max_text_chars: usize,
    pub max_total_text_chars: usize,
    pub max_font_px: f64,
    pub max_layers: usize,
    pub max_visible_layers_per_frame: usize,
}

impl TitleLimits {
    /// Strict ceilings enforced on all new titles, edits, previews, and renders.
    pub const STRICT: Self = Self {
        max_text_chars: MAX_TITLE_TEXT_CHARS,
        max_total_text_chars: MAX_TITLE_TOTAL_TEXT_CHARS,
        max_font_px: MAX_TITLE_FONT_PX,
        max_layers: MAX_TITLE_LAYERS,
        max_visible_layers_per_frame: MAX_TITLE_VISIBLE_LAYERS_PER_FRAME,
    };

    /// Generous compatibility ceilings used ONLY when re-drawing an already-saved
    /// legacy title or shape whose movie file is missing from disk, while still
    /// bounding memory/CPU against crafted project files.
    pub const LEGACY_REMAKE: Self = Self {
        max_text_chars: 100_000,
        max_total_text_chars: 500_000,
        max_font_px: 2_048.0,
        max_layers: 20_000,
        max_visible_layers_per_frame: 512,
    };
}

fn format_usize(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().enumerate() {
        if idx > 0 && (s.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Limit violation produced by [`super::validate`].
#[derive(Debug, thiserror::Error)]
pub enum TitleLimitError {
    /// A text layer's string exceeded `max`.
    #[error("The title text exceeds the {}-character limit.", format_usize(*.max))]
    TextTooLong { len: usize, max: usize },
    /// Total text across all layers exceeded `max`.
    #[error("The title's combined text exceeds the {}-character limit.", format_usize(*.max))]
    TotalTextTooLong { total: usize, max: usize },
    /// A text layer's `font_px` exceeded `max`.
    #[error("The title font size exceeds the {max:.0} px limit.")]
    FontTooLarge { font_px: f64, max: f64 },
    /// A spec's layer count exceeded `max`.
    #[error("The title has too many layers (limit {}).", format_usize(*.max))]
    TooManyLayers { count: usize, max: usize },
    /// Simultaneously visible layers in one frame exceeded `max`.
    #[error("Too many title layers are visible at the same time (limit {}).", format_usize(*.max))]
    TooManyVisibleLayers { count: usize, max: usize },
    /// Text scalars times visible frames exceed the shaping budget.
    #[error("The title has too much text for its length to draw.")]
    ShapingWorkTooLarge { work: u128, max: u128 },
}

impl TitleLimitError {
    pub(crate) fn into_cut_error(self) -> CutError {
        let message = self.to_string();
        match self {
            Self::TextTooLong { len, max } => CutError::new(
                error_codes::INVALID_ARGS,
                message,
                format!("title or shape text has {len} characters, above the {max}-character limit"),
            )
            .with_suggested_action(format!(
                "Shorten the text to {} characters or fewer, then try again.",
                format_usize(max)
            )),
            Self::TotalTextTooLong { total, max } => CutError::new(
                error_codes::INVALID_ARGS,
                message,
                format!("combined text across all title layers or cues is {total} characters, above the {max}-character total budget"),
            )
            .with_suggested_action(
                "Shorten the selected range or split the captions or title into shorter segments, then try again.",
            ),
            Self::FontTooLarge { font_px, max } => CutError::new(
                error_codes::INVALID_ARGS,
                message,
                format!("font_px is {font_px}, above the {max:.0} px limit"),
            )
            .with_suggested_action(format!(
                "Choose a font size of {max:.0} px or smaller, then try again."
            )),
            Self::TooManyLayers { count, max } => CutError::new(
                error_codes::INVALID_ARGS,
                message,
                format!("title spec has {count} layers, above the {max}-layer limit"),
            )
            .with_suggested_action(
                "Shorten the selected range or split the title into shorter segments, then try again.",
            ),
            Self::TooManyVisibleLayers { count, max } => CutError::new(
                error_codes::INVALID_ARGS,
                message,
                format!("up to {count} layers are visible on a single frame, above the {max}-layer per-frame limit"),
            )
            .with_suggested_action(
                "Reduce overlapping captions or shorten the title text, then try again.",
            ),
            Self::ShapingWorkTooLarge { work, max } => CutError::new(
                error_codes::INVALID_ARGS,
                message,
                format!("the title needs {work} text-scalar frames of shaping, above the {max} budget"),
            )
            .with_suggested_action(
                "Shorten the title's text or its length, then try again.",
            ),
        }
    }
}

/// Validate a title or shape label string against `max` Unicode scalar values.
/// Uses bounded scanning so huge inputs fail after at most `max + 1` scalars.
pub fn validate_text_chars_with_limit(text: &str, max: usize) -> Result<usize, CutError> {
    let len = text.chars().take(max.saturating_add(1)).count();
    if len > max {
        return Err(TitleLimitError::TextTooLong { len, max }.into_cut_error());
    }
    Ok(len)
}

/// Validate a title or shape label string against [`MAX_TITLE_TEXT_CHARS`].
pub fn validate_text_chars(text: &str) -> Result<(), CutError> {
    validate_text_chars_with_limit(text, MAX_TITLE_TEXT_CHARS).map(|_| ())
}

/// Validate total text scalar count against `max`.
pub fn validate_total_text_chars_with_limit(total: usize, max: usize) -> Result<(), CutError> {
    if total > max {
        return Err(TitleLimitError::TotalTextTooLong { total, max }.into_cut_error());
    }
    Ok(())
}

/// Validate a title or shape font size (`0 < font_px <= max`).
pub fn validate_font_px_with_limit(font_px: f64, max: f64) -> Result<(), CutError> {
    if !font_px.is_finite() || font_px <= 0.0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "The title font size must be greater than zero.",
            "font_px must be a finite number greater than zero",
        )
        .with_suggested_action(format!(
            "Choose a font size between 1 and {max:.0} px, then try again."
        )));
    }
    if font_px > max {
        return Err(TitleLimitError::FontTooLarge { font_px, max }.into_cut_error());
    }
    Ok(())
}

/// Validate a title or shape font size (`0 < font_px <= MAX_TITLE_FONT_PX`).
pub fn validate_font_px(font_px: f64) -> Result<(), CutError> {
    validate_font_px_with_limit(font_px, MAX_TITLE_FONT_PX)
}

/// Validate a title layer count against `max`.
pub fn validate_layer_count_with_limit(count: usize, max: usize) -> Result<(), CutError> {
    if count > max {
        return Err(TitleLimitError::TooManyLayers { count, max }.into_cut_error());
    }
    Ok(())
}

/// Validate a title layer count against [`MAX_TITLE_LAYERS`].
pub fn validate_layer_count(count: usize) -> Result<(), CutError> {
    validate_layer_count_with_limit(count, MAX_TITLE_LAYERS)
}

/// Validate simultaneous visible layers on a single frame against `max`.
pub fn validate_visible_layer_count_with_limit(count: usize, max: usize) -> Result<(), CutError> {
    if count > max {
        return Err(TitleLimitError::TooManyVisibleLayers { count, max }.into_cut_error());
    }
    Ok(())
}

pub(super) fn validate_layers_len(count: usize, limits: &TitleLimits) -> Result<(), TitleError> {
    if count == 0 {
        return Err(TitleError::NoLayers);
    }
    if count > limits.max_layers {
        return Err(TitleError::Limit(TitleLimitError::TooManyLayers {
            count,
            max: limits.max_layers,
        }));
    }
    Ok(())
}

pub(super) fn validate_text_layer(
    i: usize,
    text: &str,
    font_px: f64,
    limits: &TitleLimits,
) -> Result<usize, TitleError> {
    if !font_px.is_finite() || font_px <= 0.0 {
        return Err(TitleError::InvalidSpec(format!(
            "layer {i} font_px must be greater than zero"
        )));
    }
    if font_px > limits.max_font_px {
        return Err(TitleError::Limit(TitleLimitError::FontTooLarge {
            font_px,
            max: limits.max_font_px,
        }));
    }
    let len = text
        .chars()
        .take(limits.max_text_chars.saturating_add(1))
        .count();
    if len > limits.max_text_chars {
        return Err(TitleError::Limit(TitleLimitError::TextTooLong {
            len,
            max: limits.max_text_chars,
        }));
    }
    Ok(len)
}

pub(super) fn validate_total_and_visible(
    total_chars: usize,
    spec: &TitleSpec,
    limits: &TitleLimits,
) -> Result<(), TitleError> {
    if total_chars > limits.max_total_text_chars {
        return Err(TitleError::Limit(TitleLimitError::TotalTextTooLong {
            total: total_chars,
            max: limits.max_total_text_chars,
        }));
    }
    let visible = budget::max_visible_layers_in_spec(&spec.layers);
    if visible > limits.max_visible_layers_per_frame {
        return Err(TitleError::Limit(TitleLimitError::TooManyVisibleLayers {
            count: visible,
            max: limits.max_visible_layers_per_frame,
        }));
    }
    Ok(())
}

/// Convert a [`TitleError`] into a structured [`CutError`], keeping validation
/// refusals as `invalid_args` with plain sentences and next steps.
pub fn title_error_to_cut_error(err: TitleError) -> CutError {
    match err {
        TitleError::Limit(limit) => limit.into_cut_error(),
        TitleError::NoLayers
        | TitleError::ZeroFps
        | TitleError::ZeroDuration
        | TitleError::NoKeyframes(_)
        | TitleError::UnsortedKeyframes(_)
        | TitleError::BadColor(_)
        | TitleError::InvalidSpec(_) => CutError::new(
            error_codes::INVALID_ARGS,
            err.to_string(),
            "the title specification failed validation",
        )
        .with_suggested_action("Check the title settings and try again."),
        TitleError::SvgParse(_) | TitleError::PngWrite(_) | TitleError::PixmapAlloc(_, _) => {
            CutError::new(
                error_codes::FFMPEG,
                "A title frame could not be created",
                err.to_string(),
            )
            .with_outside_cause()
            .with_suggested_action("Try the title again; if it still fails, report this message.")
        }
    }
}

/// Validate a [`TitleSpec`] against [`TitleLimits::STRICT`] and return any violation as a [`CutError`].
pub fn validate_spec_for_cut(spec: &TitleSpec) -> Result<(), CutError> {
    validate_spec_for_cut_with_limits(spec, &TitleLimits::STRICT)
}

/// Validate a [`TitleSpec`] against `limits` and return any violation as a [`CutError`].
pub fn validate_spec_for_cut_with_limits(
    spec: &TitleSpec,
    limits: &TitleLimits,
) -> Result<(), CutError> {
    super::validate_with_limits(spec, limits).map_err(title_error_to_cut_error)
}

/// Parse a strict `#RRGGBB` color into (r,g,b). Anything else -> [`TitleError::BadColor`].
pub(super) fn parse_hex_color(s: &str) -> Result<(u8, u8, u8), TitleError> {
    let bytes = s.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' {
        return Err(TitleError::BadColor(s.to_string()));
    }
    let hex = |a: u8, b: u8| -> Option<u8> {
        let h = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        };
        Some(h(a)? * 16 + h(b)?)
    };
    match (
        hex(bytes[1], bytes[2]),
        hex(bytes[3], bytes[4]),
        hex(bytes[5], bytes[6]),
    ) {
        (Some(r), Some(g), Some(b)) => Ok((r, g, b)),
        _ => Err(TitleError::BadColor(s.to_string())),
    }
}

/// Refuse a title whose text shaping would cost more than the fixed budget,
/// before any frame is drawn or any temporary file is opened.
pub(crate) fn validate_draw_budget(shaping_work: u128) -> Result<(), TitleLimitError> {
    if shaping_work > MAX_TITLE_SHAPING_WORK {
        return Err(TitleLimitError::ShapingWorkTooLarge {
            work: shaping_work,
            max: MAX_TITLE_SHAPING_WORK,
        });
    }
    Ok(())
}
