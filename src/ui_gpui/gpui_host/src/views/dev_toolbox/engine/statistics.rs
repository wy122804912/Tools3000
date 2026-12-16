use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub characters: usize,
    pub words: usize,
    pub lines: usize,
    pub bytes: usize,
}

impl Statistics {
    pub fn count(text: &str) -> Self {
        // 按字素簇计数，例如组合重音和家庭表情。CRLF 视作一次换行。
        let mut lines = usize::from(!text.is_empty());
        let mut characters = 0;
        for grapheme in text.graphemes(true) {
            characters += 1;
            if matches!(grapheme, "\r\n" | "\n" | "\r" | "\u{2028}" | "\u{2029}") {
                lines += 1;
            }
        }
        Self {
            characters,
            words: text.unicode_words().count(),
            lines,
            bytes: text.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_graphemes_words_lines_and_utf8_bytes() {
        assert_eq!(Statistics::count(""), Statistics::default());
        assert_eq!(
            Statistics::count("One two\n三"),
            Statistics {
                characters: 9,
                words: 3,
                lines: 2,
                bytes: 11
            }
        );
        let sample = "e\u{301}👨‍👩‍👦\r\n";
        assert_eq!(
            Statistics::count(sample),
            Statistics {
                characters: 3,
                words: 1,
                lines: 2,
                bytes: sample.len()
            }
        );
        assert_eq!(Statistics::count("a\r\nb\rc\n\n").lines, 5);
        assert_eq!(Statistics::count(" \n  ").words, 0);
        assert_eq!(Statistics::count("hi, 123!").words, 2);
    }
}
