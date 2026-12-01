//! Text normalization shared by SRT and WebVTT cue writers.

/// Keep display lines inside one cue without allowing cue separators or timing lines.
pub fn cue_text(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let without_controls: String = normalized
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect();
    let lines = without_controls
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let mut safe = String::with_capacity(lines.len());
    for c in lines.chars() {
        if c == '>' {
            // Removing only one dash can expose another `-->` in `--->`.
            while safe.ends_with("--") {
                safe.pop();
            }
        }
        safe.push(c);
    }
    safe
}

#[cfg(test)]
mod tests {
    use super::cue_text;

    #[test]
    fn overlapping_arrows_cannot_reappear() {
        assert_eq!(cue_text("one ---> two ----> three"), "one -> two -> three");
        assert_eq!(cue_text(&format!("{}>", "-".repeat(100_000))), "->");
    }

    #[test]
    fn normalizes_line_endings_removes_controls_and_empty_lines() {
        assert_eq!(
            cue_text("\r\nfirst\rsecond\r\n \t\r\nthird\u{0}\u{1f}\u{7f}\u{85}\u{9f}é\n"),
            "first\nsecond\nthirdé"
        );
        assert_eq!(cue_text("line one\nline two"), "line one\nline two");
        assert_eq!(cue_text("  \n\t\u{85}\r\n"), "");
        assert_eq!(cue_text("-\u{0}->"), "->");
    }
}
