//! Search and replace over a [`TextDocument`].
//!
//! Matches are reported as character ranges so they map directly to caret and
//! selection positions. ASCII case folding is used for case-insensitive search,
//! which is exact for source code and never changes character counts.

use crate::TextDocument;

/// Search configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            whole_word: false,
        }
    }
}

/// One match as a character range `[start, end)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

impl TextDocument {
    /// All non-overlapping matches of `needle`.
    pub fn find_all(&self, needle: &str, options: SearchOptions) -> Vec<Match> {
        let mut matches = Vec::new();
        if needle.is_empty() {
            return matches;
        }
        let haystack: Vec<char> = self.text().chars().collect();
        let pattern: Vec<char> = needle.chars().collect();
        if pattern.len() > haystack.len() {
            return matches;
        }

        let mut start = 0usize;
        while start + pattern.len() <= haystack.len() {
            let equal = pattern.iter().enumerate().all(|(offset, &expected)| {
                let actual = haystack[start + offset];
                if options.case_sensitive {
                    actual == expected
                } else {
                    actual == expected || actual.eq_ignore_ascii_case(&expected)
                }
            });
            let whole_word_ok = !options.whole_word
                || ((start == 0 || !is_word_char(haystack[start - 1]))
                    && (start + pattern.len() == haystack.len()
                        || !is_word_char(haystack[start + pattern.len()])));
            if equal && whole_word_ok {
                matches.push(Match {
                    start,
                    end: start + pattern.len(),
                });
                start += pattern.len();
            } else {
                start += 1;
            }
        }
        matches
    }

    /// Next match at or after `from`, wrapping around.
    pub fn find_next(&self, needle: &str, options: SearchOptions, from: usize) -> Option<Match> {
        let matches = self.find_all(needle, options);
        matches
            .iter()
            .copied()
            .find(|m| m.start >= from)
            .or_else(|| matches.first().copied())
    }

    /// Previous match entirely before `from`, wrapping around.
    pub fn find_prev(&self, needle: &str, options: SearchOptions, from: usize) -> Option<Match> {
        let matches = self.find_all(needle, options);
        matches
            .iter()
            .copied()
            .rev()
            .find(|m| m.end <= from)
            .or_else(|| matches.last().copied())
    }

    /// Replace every match in one undoable edit; returns the match count.
    pub fn replace_all(
        &mut self,
        needle: &str,
        replacement: &str,
        options: SearchOptions,
    ) -> usize {
        let matches = self.find_all(needle, options);
        if matches.is_empty() {
            return 0;
        }
        let chars: Vec<char> = self.text().chars().collect();
        let mut out = String::with_capacity(chars.len());
        let mut cursor = 0usize;
        for m in &matches {
            out.extend(chars[cursor..m.start].iter());
            out.push_str(replacement);
            cursor = m.end;
        }
        out.extend(chars[cursor..].iter());
        self.apply_ui_text(&out);
        matches.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> TextDocument {
        TextDocument::from_text("fn main() {\n    let main_value = 1; // main\n}\n")
    }

    #[test]
    fn finds_all_occurrences() {
        let matches = doc().find_all("main", SearchOptions::default());
        assert_eq!(matches.len(), 3);
        assert_eq!(matches[0], Match { start: 3, end: 7 });
    }

    #[test]
    fn case_sensitivity() {
        let text = "Main main MAIN";
        let doc = TextDocument::from_text(text);
        assert_eq!(
            doc.find_all("main", SearchOptions::default()).len(),
            3
        );
        assert_eq!(
            doc.find_all(
                "main",
                SearchOptions {
                    case_sensitive: true,
                    ..Default::default()
                }
            )
            .len(),
            1
        );
    }

    #[test]
    fn whole_word() {
        let doc = TextDocument::from_text("main main_value domain");
        let matches = doc.find_all(
            "main",
            SearchOptions {
                case_sensitive: true,
                whole_word: true,
            },
        );
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].start, 0);
    }

    #[test]
    fn non_overlapping_matches() {
        let doc = TextDocument::from_text("aaaa");
        let matches = doc.find_all("aa", SearchOptions::default());
        assert_eq!(matches.len(), 2);
        assert_eq!((matches[0].start, matches[0].end), (0, 2));
        assert_eq!((matches[1].start, matches[1].end), (2, 4));
    }

    #[test]
    fn next_and_prev_wrap() {
        let doc = TextDocument::from_text("aXbXc");
        let options = SearchOptions::default();
        assert_eq!(doc.find_next("X", options, 0).unwrap().start, 1);
        assert_eq!(doc.find_next("X", options, 2).unwrap().start, 3);
        // Wrap around.
        assert_eq!(doc.find_next("X", options, 4).unwrap().start, 1);
        assert_eq!(doc.find_prev("X", options, 3).unwrap().start, 1);
        assert_eq!(doc.find_prev("X", options, 1).unwrap().start, 3);
    }

    #[test]
    fn replace_all_is_one_edit() {
        let mut doc = TextDocument::from_text("let a = foo; let b = foo;");
        let count = doc.replace_all("foo", "bar", SearchOptions::default());
        assert_eq!(count, 2);
        assert_eq!(doc.text(), "let a = bar; let b = bar;");
        assert!(doc.undo());
        assert_eq!(doc.text(), "let a = foo; let b = foo;");
    }

    #[test]
    fn empty_needle_matches_nothing() {
        let doc = TextDocument::from_text("anything");
        assert!(doc.find_all("", SearchOptions::default()).is_empty());
    }
}
