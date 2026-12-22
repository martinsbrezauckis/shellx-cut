use super::*;

#[test]
fn generated_caption_budget_counts_characters_and_keeps_word_timing() {
    for word in ["a", "ā", "я", "字"] {
        let words = (0..22)
            .map(|i| (i * 200, i * 200 + 100, word.to_owned()))
            .collect();
        let cues = caption_cues_from_timeline_words(words, None, "test_", 0);
        assert_eq!(cues.len(), 2, "{word}");
        assert_eq!(cues[0].text.chars().count(), 41, "{word}");
        assert_eq!(cues[0].range_ms, [0, 4_100], "{word}");
        assert_eq!(cues[1].text, word, "{word}");
        assert_eq!(cues[1].range_ms, [4_200, 4_300], "{word}");
    }
}
