use cut_core::CutError;

use super::super::TitleLayer;
use super::{
    validate_layer_count_with_limit, validate_total_text_chars_with_limit,
    validate_visible_layer_count_with_limit, TitleLimits,
};

const VISIBILITY_OPACITY_THRESHOLD: f64 = 1e-3;

#[derive(Clone, Copy)]
struct ActiveInterval {
    start: f64,
    start_closed: bool,
    end: f64,
    end_closed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SweepKind {
    EndOpen = 0,
    StartClosed = 1,
    EndClosed = 2,
    StartOpen = 3,
}

struct SweepEvent {
    t: f64,
    kind: SweepKind,
}

fn push_merged_interval(out: &mut Vec<ActiveInterval>, next: ActiveInterval) {
    if !next.start_closed && !next.end_closed && next.start >= next.end {
        return;
    }
    if next.start > next.end {
        return;
    }
    if let Some(prev) = out.last_mut() {
        let overlaps = prev.end > next.start
            || (prev.end == next.start && (prev.end_closed || next.start_closed));
        if overlaps {
            if next.end > prev.end {
                prev.end = next.end;
                prev.end_closed = next.end_closed;
            } else if next.end == prev.end {
                prev.end_closed = prev.end_closed || next.end_closed;
            }
            return;
        }
    }
    out.push(next);
}

fn layer_active_intervals(layer: &TitleLayer) -> Vec<ActiveInterval> {
    let kfs = &layer.keyframes;
    let mut intervals = Vec::new();
    if kfs.is_empty() {
        return intervals;
    }
    if kfs[0].opacity >= VISIBILITY_OPACITY_THRESHOLD {
        push_merged_interval(
            &mut intervals,
            ActiveInterval {
                start: 0.0,
                start_closed: true,
                end: kfs[0].t,
                end_closed: true,
            },
        );
    }
    for w in kfs.windows(2) {
        let a = &w[0];
        let b = &w[1];
        let a_vis = a.opacity >= VISIBILITY_OPACITY_THRESHOLD;
        let b_vis = b.opacity >= VISIBILITY_OPACITY_THRESHOLD;
        if b.t - a.t <= f64::EPSILON {
            if a_vis {
                push_merged_interval(
                    &mut intervals,
                    ActiveInterval {
                        start: a.t,
                        start_closed: true,
                        end: a.t,
                        end_closed: true,
                    },
                );
            }
            if b_vis {
                push_merged_interval(
                    &mut intervals,
                    ActiveInterval {
                        start: b.t,
                        start_closed: true,
                        end: b.t,
                        end_closed: true,
                    },
                );
            }
        } else if a_vis || b_vis {
            push_merged_interval(
                &mut intervals,
                ActiveInterval {
                    start: a.t,
                    start_closed: a_vis,
                    end: b.t,
                    end_closed: b_vis,
                },
            );
        }
    }
    let last = &kfs[kfs.len() - 1];
    if last.opacity >= VISIBILITY_OPACITY_THRESHOLD {
        push_merged_interval(
            &mut intervals,
            ActiveInterval {
                start: last.t,
                start_closed: true,
                end: 1.0,
                end_closed: true,
            },
        );
    }
    intervals
}

/// Conservative O(1)-per-frame culling span `(min_t, max_t)` where `opacity >= 1e-3`
/// is possible, or `None` if the layer is invisible for the entire `[0, 1]` range.
pub(in crate::title) fn layer_visible_bounds(layer: &TitleLayer) -> Option<(f64, f64)> {
    let intervals = layer_active_intervals(layer);
    let first = intervals.first()?;
    let last = intervals.last()?;
    Some((first.start, last.end))
}

/// Exact maximum number of layers that can have `opacity >= 1e-3` simultaneously
/// at any normalized time `t` in `[0.0, 1.0]`.
pub(super) fn max_visible_layers_in_spec(layers: &[TitleLayer]) -> usize {
    let mut events = Vec::new();
    for layer in layers {
        for iv in layer_active_intervals(layer) {
            events.push(SweepEvent {
                t: iv.start,
                kind: if iv.start_closed {
                    SweepKind::StartClosed
                } else {
                    SweepKind::StartOpen
                },
            });
            events.push(SweepEvent {
                t: iv.end,
                kind: if iv.end_closed {
                    SweepKind::EndClosed
                } else {
                    SweepKind::EndOpen
                },
            });
        }
    }
    events.sort_by(|a, b| a.t.total_cmp(&b.t).then_with(|| a.kind.cmp(&b.kind)));
    let mut active: usize = 0;
    let mut max_active: usize = 0;
    for ev in events {
        match ev.kind {
            SweepKind::StartClosed | SweepKind::StartOpen => {
                active += 1;
                max_active = max_active.max(active);
            }
            SweepKind::EndOpen | SweepKind::EndClosed => {
                active = active.saturating_sub(1);
            }
        }
    }
    max_active
}

fn prefix_expansion_total_chars(words: &[&str]) -> usize {
    let k = words.len().max(1);
    let mut total = 0usize;
    for (i, w) in words.iter().enumerate() {
        total = total.saturating_add(w.chars().count().saturating_mul(k - i));
    }
    total.saturating_add(k.saturating_mul(k.saturating_sub(1)) / 2)
}

/// Check template layer/text/visibility expansion BEFORE `build_template` runs
/// expensive `usvg` width measurements or allocates quadratic prefix strings.
pub fn validate_template_inputs_with_limits(
    template: &str,
    text: &str,
    limits: &TitleLimits,
) -> Result<(), CutError> {
    match template {
        "word_pop" => {
            let count = text.split_whitespace().count().max(1);
            validate_layer_count_with_limit(count, limits.max_layers)?;
            validate_visible_layer_count_with_limit(count, limits.max_visible_layers_per_frame)?;
        }
        "typewriter" => {
            if text.chars().take(49).count() > 48 {
                let words: Vec<&str> = text.split_whitespace().collect();
                let count = words.len().max(1);
                validate_layer_count_with_limit(count, limits.max_layers)?;
                let total = if words.is_empty() {
                    text.chars().count()
                } else {
                    prefix_expansion_total_chars(&words)
                };
                validate_total_text_chars_with_limit(total, limits.max_total_text_chars)?;
            }
        }
        "caption_karaoke" => {
            let words: Vec<&str> = text.split_whitespace().collect();
            let k = words.len().max(1);
            validate_layer_count_with_limit(k + 1, limits.max_layers)?;
            let base = text.chars().count();
            let prefixes = if words.is_empty() {
                base
            } else {
                prefix_expansion_total_chars(&words)
            };
            validate_total_text_chars_with_limit(
                base.saturating_add(prefixes),
                limits.max_total_text_chars,
            )?;
        }
        _ => {}
    }
    Ok(())
}

/// Check maximum overlapping kinetic cue spans BEFORE cloning or sorting cue strings.
pub fn validate_kinetic_spans_visible(
    spans: &[(u64, u64)],
    dur_ms: u64,
    limits: &TitleLimits,
) -> Result<(), CutError> {
    let dur = dur_ms.max(1) as f64;
    let mut events = Vec::with_capacity(spans.len() * 2);
    for &(cs, ce) in spans {
        if ce > cs && ((ce - cs) as f64 / dur) > 1e-9 {
            events.push((cs, 1u8));
            events.push((ce, 0u8));
        }
    }
    // End (0) before Start (1) at equal timestamps so adjacent cues do not overlap.
    events.sort_unstable();
    let mut active: usize = 0;
    let mut max_active: usize = 0;
    for (_, kind) in events {
        if kind == 1 {
            active += 1;
            max_active = max_active.max(active);
        } else {
            active = active.saturating_sub(1);
        }
    }
    validate_visible_layer_count_with_limit(max_active, limits.max_visible_layers_per_frame)
}
