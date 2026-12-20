/// A user limit for renders, including segmented exports. Probe and scrub
/// commands are deliberately unaffected.
pub fn render_cap() -> Option<u32> {
    parse_cap(std::env::var("SHELLX_CUT_RENDER_THREADS").ok().as_deref())
}

fn parse_cap(value: Option<&str>) -> Option<u32> {
    value?.trim().parse().ok().filter(|n| *n > 0)
}

/// Before the first input, -threads controls its decoder. Output-side
/// libx264 gets its own limit in render::resources and export preflight.
/// A window's CPU share and the requested cap are both upper bounds.
pub(super) fn render_thread_flags(share: Option<u32>, cap: Option<u32>) -> Vec<String> {
    let count = match (share, cap) {
        (Some(n), Some(limit)) => n.min(limit),
        (Some(n), None) | (None, Some(n)) => n,
        (None, None) => return Vec::new(),
    };
    vec![
        "-threads".into(),
        count.to_string(),
        "-filter_complex_threads".into(),
        count.to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn render_cap_accepts_only_positive_counts() {
        assert_eq!(parse_cap(Some(" 4 ")), Some(4));
        for raw in [None, Some("0"), Some("-1"), Some("notanumber")] {
            assert_eq!(parse_cap(raw), None);
        }
    }
    #[test]
    fn render_thread_flags_preserve_the_tighter_bound() {
        let four = ["-threads", "4", "-filter_complex_threads", "4"];
        assert!(render_thread_flags(None, None).is_empty());
        assert_eq!(render_thread_flags(None, Some(4)), four);
        assert_eq!(render_thread_flags(Some(4), None), four);
        assert_eq!(render_thread_flags(Some(24), Some(4)), four);
        assert_eq!(render_thread_flags(Some(4), Some(24)), four);
    }
}
