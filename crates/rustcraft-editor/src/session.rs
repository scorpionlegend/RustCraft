//! Caret, selection and editing commands on top of [`TextDocument`].
//!
//! Supports multiple selections (VS Code-style multi-cursor). The first
//! selection is the primary one: it drives scrolling, find and status info.
//! Every editing command is applied to all selections inside one undo group.
//! UI independent and fully unit tested.

use crate::{TextDocument, search::SearchOptions};

/// One cursor with its selection anchor. `anchor == caret` means no
/// selection; otherwise the range is `[min, max)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub caret: usize,
}

impl Selection {
    pub fn caret(caret: usize) -> Self {
        Self {
            anchor: caret,
            caret,
        }
    }

    pub fn range(start: usize, end: usize) -> Self {
        Self {
            anchor: start,
            caret: end,
        }
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.caret)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.caret)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.caret
    }
}

/// An editing session: one document plus one or more selections.
#[derive(Clone, Debug)]
pub struct EditorSession {
    document: TextDocument,
    selections: Vec<Selection>,
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

impl EditorSession {
    pub fn new(document: TextDocument) -> Self {
        Self {
            document,
            selections: vec![Selection::caret(0)],
        }
    }

    pub fn from_text(text: &str) -> Self {
        Self::new(TextDocument::from_text(text))
    }

    pub fn document(&self) -> &TextDocument {
        &self.document
    }

    pub fn document_mut(&mut self) -> &mut TextDocument {
        &mut self.document
    }

    pub fn text(&self) -> String {
        self.document.text()
    }

    /// All selections, primary first.
    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    /// The primary (first) selection.
    pub fn primary(&self) -> Selection {
        self.selections[0]
    }

    pub fn caret(&self) -> usize {
        self.primary().caret
    }

    /// 0-based `(line, column)` of the primary caret.
    pub fn caret_line_col(&self) -> (usize, usize) {
        self.document.char_to_line_col(self.caret())
    }

    /// 0-based positions of every caret.
    pub fn carets_line_col(&self) -> Vec<(usize, usize)> {
        self.selections
            .iter()
            .map(|selection| self.document.char_to_line_col(selection.caret))
            .collect()
    }

    /// Normalized selection range of the primary selection.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let primary = self.primary();
        if primary.is_empty() {
            None
        } else {
            Some((primary.start(), primary.end()))
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selections.iter().any(|selection| !selection.is_empty())
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        Some(self.document.slice(start, end))
    }

    /// Text of every non-empty selection, in order.
    pub fn selected_texts(&self) -> Vec<String> {
        self.selections
            .iter()
            .filter(|selection| !selection.is_empty())
            .map(|selection| self.document.slice(selection.start(), selection.end()))
            .collect()
    }

    /// Sort, merge overlapping selections and keep the primary first.
    fn normalize(&mut self) {
        if self.selections.is_empty() {
            self.selections.push(Selection::caret(0));
            return;
        }
        let primary_caret = self.selections[0].caret;
        let mut sorted = std::mem::take(&mut self.selections);
        sorted.sort_by_key(|selection| (selection.start(), selection.end()));

        let mut merged: Vec<Selection> = Vec::new();
        for selection in sorted {
            match merged.last_mut() {
                Some(last) if selection.start() <= last.end() => {
                    let start = last.start().min(selection.start());
                    let end = last.end().max(selection.end());
                    *last = Selection::range(start, end);
                }
                _ => merged.push(selection),
            }
        }

        if let Some(index) = merged
            .iter()
            .position(|selection| selection.start() <= primary_caret && primary_caret <= selection.end())
        {
            merged.swap(0, index);
        }
        self.selections = merged;
    }

    fn map_selections(
        &mut self,
        mut map: impl FnMut(&TextDocument, Selection) -> Selection,
    ) {
        let document = &self.document;
        let mapped: Vec<Selection> = self
            .selections
            .iter()
            .copied()
            .map(|selection| map(document, selection))
            .collect();
        self.selections = mapped;
        self.normalize();
    }

    /// Move the primary caret, collapsing other selections.
    pub fn move_to(&mut self, index: usize, extend: bool) {
        let index = index.min(self.document.len_chars());
        if extend {
            let primary = self.primary();
            let anchor = if primary.is_empty() {
                primary.caret
            } else {
                primary.anchor
            };
            self.selections = vec![Selection { anchor, caret: index }];
        } else {
            self.selections = vec![Selection::caret(index)];
        }
    }

    /// Place the caret at a line/column (mouse click), extending if requested.
    pub fn move_to_line_col(&mut self, line: usize, column: usize, extend: bool) {
        let index = self.document.line_col_to_char(line, column);
        self.move_to(index, extend);
    }

    /// Add a cursor at `index` (Alt+Click).
    pub fn add_cursor(&mut self, index: usize) {
        let index = index.min(self.document.len_chars());
        self.selections.push(Selection::caret(index));
        self.normalize();
    }

    /// Add a cursor on the line below/above the primary cursor.
    pub fn add_cursor_vertical(&mut self, down: bool) {
        let (line, column) = self.caret_line_col();
        let target = if down { line + 1 } else { line.saturating_sub(1) };
        if target == line || target >= self.document.len_lines() {
            return;
        }
        let index = self.document.line_col_to_char(target, column);
        self.add_cursor(index);
    }

    /// Select every occurrence of the primary selection (Ctrl+Shift+L).
    pub fn select_all_occurrences(&mut self) {
        let primary = self.primary();
        if primary.is_empty() {
            return;
        }
        let needle = self
            .document
            .slice(primary.start(), primary.end());
        let matches = self.document.find_all(
            &needle,
            SearchOptions {
                case_sensitive: true,
                whole_word: false,
            },
        );
        if matches.is_empty() {
            return;
        }
        self.selections = matches
            .iter()
            .map(|m| Selection::range(m.start, m.end))
            .collect();
        self.normalize();
    }

    /// Add the next occurrence of the primary selection (Ctrl+D). With no
    /// selection, select the word under the caret first.
    pub fn select_next_occurrence(&mut self) {
        let primary = self.primary();
        if primary.is_empty() {
            self.select_word_at(primary.caret);
            return;
        }
        let needle = self.document.slice(primary.start(), primary.end());
        let matches = self.document.find_all(
            &needle,
            SearchOptions {
                case_sensitive: true,
                whole_word: false,
            },
        );
        let existing: Vec<(usize, usize)> = self
            .selections
            .iter()
            .map(|selection| (selection.start(), selection.end()))
            .collect();
        if let Some(next) = matches
            .into_iter()
            .find(|m| m.start >= primary.end() && !existing.contains(&(m.start, m.end)))
        {
            self.selections.push(Selection::range(next.start, next.end));
            self.normalize();
        }
    }

    /// Select the word around `index` (double-click).
    pub fn select_word_at(&mut self, index: usize) {
        let (line, column) = self.document.char_to_line_col(index);
        let chars: Vec<char> = self
            .document
            .line(line)
            .trim_end_matches(['\n', '\r'])
            .chars()
            .collect();
        if column >= chars.len() || !is_word_char(chars[column]) {
            return;
        }
        let mut start = column;
        while start > 0 && is_word_char(chars[start - 1]) {
            start -= 1;
        }
        let mut end = column;
        while end < chars.len() && is_word_char(chars[end]) {
            end += 1;
        }
        let start_index = self.document.line_col_to_char(line, start);
        let end_index = self.document.line_col_to_char(line, end);
        self.selections = vec![Selection::range(start_index, end_index)];
    }

    /// Keep only the primary cursor (Escape).
    pub fn collapse_cursors(&mut self) {
        self.selections.truncate(1);
    }

    /// Set an explicit selection range (used by find).
    pub fn select_range(&mut self, start: usize, end: usize) {
        let len = self.document.len_chars();
        self.selections = vec![Selection::range(start.min(len), end.min(len))];
    }

    pub fn select_all(&mut self) {
        self.selections = vec![Selection::range(0, self.document.len_chars())];
    }

    /// Remove the selected text of every selection; true when something was
    /// removed.
    pub fn delete_selection(&mut self) -> bool {
        let mut ordered: Vec<Selection> = self
            .selections
            .iter()
            .copied()
            .filter(|selection| !selection.is_empty())
            .collect();
        if ordered.is_empty() {
            return false;
        }
        ordered.sort_by_key(|selection| selection.start());

        self.document.begin_edit_group();
        let mut carets = Vec::with_capacity(ordered.len());
        for selection in ordered.iter().rev() {
            self.document
                .remove(selection.start(), selection.end() - selection.start());
            carets.push(selection.start());
        }
        self.document.end_edit_group();
        carets.reverse();
        self.selections = carets.into_iter().map(Selection::caret).collect();
        self.normalize();
        true
    }

    /// Insert text at every caret, replacing selections (one undo step).
    pub fn insert_text(&mut self, text: &str) {
        let mut ordered = self.selections.clone();
        ordered.sort_by_key(|selection| selection.start());

        self.document.begin_edit_group();
        let mut carets = Vec::with_capacity(ordered.len());
        for selection in ordered.iter().rev() {
            self.document.replace(
                selection.start(),
                selection.end() - selection.start(),
                text,
            );
            carets.push(selection.start() + text.chars().count());
        }
        self.document.end_edit_group();

        carets.reverse();
        self.selections = carets.into_iter().map(Selection::caret).collect();
        self.normalize();
    }

    /// Insert a newline at every caret, keeping each line's indentation.
    pub fn insert_newline(&mut self) {
        let mut ordered = self.selections.clone();
        ordered.sort_by_key(|selection| selection.start());

        self.document.begin_edit_group();
        let mut carets = Vec::with_capacity(ordered.len());
        for selection in ordered.iter().rev() {
            let (line, _) = self.document.char_to_line_col(selection.start());
            let indent: String = self
                .document
                .line(line)
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            let insert = format!("\n{indent}");
            self.document.replace(
                selection.start(),
                selection.end() - selection.start(),
                &insert,
            );
            carets.push(selection.start() + insert.chars().count());
        }
        self.document.end_edit_group();

        carets.reverse();
        self.selections = carets.into_iter().map(Selection::caret).collect();
        self.normalize();
    }

    /// Delete before every caret (or every selection).
    pub fn backspace(&mut self) {
        let mut ordered = self.selections.clone();
        ordered.sort_by_key(|selection| selection.start());

        self.document.begin_edit_group();
        let mut carets = Vec::with_capacity(ordered.len());
        for selection in ordered.iter().rev() {
            let (start, count) = if !selection.is_empty() {
                (selection.start(), selection.end() - selection.start())
            } else if selection.caret > 0 {
                (selection.caret - 1, 1)
            } else {
                (0, 0)
            };
            if count > 0 {
                self.document.remove(start, count);
            }
            carets.push(start);
        }
        self.document.end_edit_group();

        carets.reverse();
        self.selections = carets.into_iter().map(Selection::caret).collect();
        self.normalize();
    }

    /// Delete after every caret (or every selection).
    pub fn delete_forward(&mut self) {
        let mut ordered = self.selections.clone();
        ordered.sort_by_key(|selection| selection.start());
        let len = self.document.len_chars();

        self.document.begin_edit_group();
        for selection in ordered.iter().rev() {
            let (start, count) = if !selection.is_empty() {
                (selection.start(), selection.end() - selection.start())
            } else if selection.caret < len {
                (selection.caret, 1)
            } else {
                (selection.caret, 0)
            };
            if count > 0 {
                self.document.remove(start, count);
            }
        }
        self.document.end_edit_group();

        self.selections = ordered
            .iter()
            .map(|selection| Selection::caret(selection.start()))
            .collect();
        self.normalize();
    }

    pub fn move_left(&mut self, extend: bool) {
        self.map_selections(|_, selection| {
            let target = if !extend && !selection.is_empty() {
                selection.start()
            } else {
                selection.caret.saturating_sub(1)
            };
            Selection {
                anchor: if extend { selection.anchor } else { target },
                caret: target,
            }
        });
    }

    pub fn move_right(&mut self, extend: bool) {
        self.map_selections(|document, selection| {
            let target = if !extend && !selection.is_empty() {
                selection.end()
            } else {
                (selection.caret + 1).min(document.len_chars())
            };
            Selection {
                anchor: if extend { selection.anchor } else { target },
                caret: target,
            }
        });
    }

    pub fn move_up(&mut self, extend: bool) {
        self.map_selections(|document, selection| {
            let (line, column) = document.char_to_line_col(selection.caret);
            let target = if line == 0 {
                0
            } else {
                document.line_col_to_char(line - 1, column)
            };
            Selection {
                anchor: if extend { selection.anchor } else { target },
                caret: target,
            }
        });
    }

    pub fn move_down(&mut self, extend: bool) {
        self.map_selections(|document, selection| {
            let (line, column) = document.char_to_line_col(selection.caret);
            let target = if line + 1 >= document.len_lines() {
                document.len_chars()
            } else {
                document.line_col_to_char(line + 1, column)
            };
            Selection {
                anchor: if extend { selection.anchor } else { target },
                caret: target,
            }
        });
    }

    pub fn move_page(&mut self, lines: usize, down: bool, extend: bool) {
        self.map_selections(|document, selection| {
            let (line, column) = document.char_to_line_col(selection.caret);
            let target_line = if down {
                (line + lines).min(document.len_lines().saturating_sub(1))
            } else {
                line.saturating_sub(lines)
            };
            let target = document.line_col_to_char(target_line, column);
            Selection {
                anchor: if extend { selection.anchor } else { target },
                caret: target,
            }
        });
    }

    pub fn move_home(&mut self, extend: bool) {
        self.map_selections(|document, selection| {
            let (line, _) = document.char_to_line_col(selection.caret);
            let target = document.line_col_to_char(line, 0);
            Selection {
                anchor: if extend { selection.anchor } else { target },
                caret: target,
            }
        });
    }

    pub fn move_end(&mut self, extend: bool) {
        self.map_selections(|document, selection| {
            let (line, _) = document.char_to_line_col(selection.caret);
            let len = document
                .line(line)
                .trim_end_matches(['\n', '\r'])
                .chars()
                .count();
            let target = document.line_col_to_char(line, len);
            Selection {
                anchor: if extend { selection.anchor } else { target },
                caret: target,
            }
        });
    }

    pub fn move_document_start(&mut self, extend: bool) {
        self.map_selections(|_, selection| {
            Selection {
                anchor: if extend { selection.anchor } else { 0 },
                caret: 0,
            }
        });
    }

    pub fn move_document_end(&mut self, extend: bool) {
        self.map_selections(|document, selection| {
            let end = document.len_chars();
            Selection {
                anchor: if extend { selection.anchor } else { end },
                caret: end,
            }
        });
    }

    pub fn undo(&mut self) -> bool {
        if self.document.undo() {
            self.reset_after_history();
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.document.redo() {
            self.reset_after_history();
            true
        } else {
            false
        }
    }

    fn reset_after_history(&mut self) {
        let caret = self.caret().min(self.document.len_chars());
        self.selections = vec![Selection::caret(caret)];
    }

    /// Per-line selection ranges for every selection:
    /// `(line, start column, end column)`.
    pub fn selection_line_ranges(&self) -> Vec<(usize, usize, usize)> {
        let mut ranges = Vec::new();
        for (start, end) in self
            .selections
            .iter()
            .filter(|selection| !selection.is_empty())
            .map(|selection| (selection.start(), selection.end()))
        {
            let (start_line, start_col) = self.document.char_to_line_col(start);
            let (end_line, end_col) = self.document.char_to_line_col(end);
            for line in start_line..=end_line {
                if line == end_line && end_col == 0 && end_line > start_line {
                    break;
                }
                let line_len = self
                    .document
                    .line(line)
                    .trim_end_matches(['\n', '\r'])
                    .chars()
                    .count();
                let from = if line == start_line { start_col } else { 0 };
                let to = if line == end_line { end_col } else { line_len };
                ranges.push((line, from, to.max(from)));
            }
        }
        ranges
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(text: &str) -> EditorSession {
        EditorSession::from_text(text)
    }

    #[test]
    fn typing_and_deleting() {
        let mut s = session("abc");
        s.move_to(3, false);
        s.insert_text("def");
        assert_eq!(s.text(), "abcdef");
        s.backspace();
        assert_eq!(s.text(), "abcde");
        s.move_to(0, false);
        s.delete_forward();
        assert_eq!(s.text(), "bcde");

        s.select_all();
        s.insert_text("replacement");
        assert_eq!(s.text(), "replacement");
    }

    #[test]
    fn newline_keeps_indentation() {
        let mut s = session("fn main() {\n    let x = 1;\n}");
        s.move_to_line_col(1, 14, false);
        s.insert_newline();
        assert!(s.text().contains("    let x = 1;\n    "));
    }

    #[test]
    fn selection_ranges_per_line() {
        let mut s = session("one\ntwo\nthree");
        s.select_range(2, 9);
        let ranges = s.selection_line_ranges();
        assert_eq!(ranges, vec![(0, 2, 3), (1, 0, 3), (2, 0, 1)]);
        assert_eq!(s.selected_text().as_deref(), Some("e\ntwo\nt"));
    }

    #[test]
    fn shift_movement_extends_and_collapses() {
        let mut s = session("abcdef");
        s.move_to(2, false);
        s.move_right(true);
        s.move_right(true);
        assert_eq!(s.selection(), Some((2, 4)));
        s.move_left(false);
        assert_eq!(s.selection(), None);
        // Collapsing a selection moves to its start, like most editors.
        assert_eq!(s.caret(), 2);
    }

    #[test]
    fn vertical_movement_preserves_column() {
        let mut s = session("abcdef\nxy\n123456");
        s.move_to_line_col(0, 4, false);
        s.move_down(false);
        let (line, col) = s.caret_line_col();
        assert_eq!(line, 1);
        assert_eq!(col, 2); // clamped to short line
        s.move_down(false);
        assert_eq!(s.caret_line_col(), (2, 2));
    }

    #[test]
    fn home_end_and_document_bounds() {
        let mut s = session("hello\nworld\n");
        s.move_end(false);
        assert_eq!(s.caret_line_col(), (0, 5));
        s.move_home(false);
        assert_eq!(s.caret_line_col(), (0, 0));
        s.move_document_end(false);
        assert_eq!(s.caret(), s.document().len_chars());
        s.move_document_start(false);
        assert_eq!(s.caret(), 0);
    }

    #[test]
    fn undo_redo_through_session() {
        let mut s = session("");
        s.insert_text("hello");
        s.insert_text(" world");
        assert_eq!(s.text(), "hello world");
        assert!(s.undo());
        assert_eq!(s.text(), "hello");
        assert!(s.redo());
        assert_eq!(s.text(), "hello world");
    }

    #[test]
    fn multi_cursor_insert_is_one_undo_step() {
        let mut s = session("aa\nbb\ncc");
        s.move_to(0, false);
        s.add_cursor(3); // start of "bb"
        s.add_cursor(6); // start of "cc"
        assert_eq!(s.selections().len(), 3);
        s.insert_text("> ");
        assert_eq!(s.text(), "> aa\n> bb\n> cc");
        assert!(s.undo());
        assert_eq!(s.text(), "aa\nbb\ncc");
    }

    #[test]
    fn alt_click_adds_and_merges_cursors() {
        let mut s = session("abcdef");
        s.move_to(1, false);
        s.add_cursor(4);
        assert_eq!(s.selections().len(), 2);
        // Clicking on an existing cursor merges instead of duplicating.
        s.add_cursor(1);
        assert_eq!(s.selections().len(), 2);
    }

    #[test]
    fn vertical_cursor_addition() {
        let mut s = session("aaa\nbbb\nccc");
        s.move_to_line_col(0, 1, false);
        s.add_cursor_vertical(true);
        assert_eq!(s.selections().len(), 2);
        assert_eq!(s.carets_line_col(), vec![(0, 1), (1, 1)]);
    }

    #[test]
    fn select_next_occurrence_and_all() {
        let mut s = session("foo bar foo baz foo");
        s.move_to(0, false);
        s.select_next_occurrence(); // selects "foo" word
        assert_eq!(s.selected_text().as_deref(), Some("foo"));
        s.select_next_occurrence();
        assert_eq!(s.selections().len(), 2);
        s.select_all_occurrences();
        assert_eq!(s.selections().len(), 3);
        s.collapse_cursors();
        assert_eq!(s.selections().len(), 1);
    }

    #[test]
    fn multi_cursor_backspace_and_forward_delete() {
        let mut s = session("ab\ncd");
        s.move_to(2, false); // end of "ab"
        s.add_cursor(5); // end of "cd"
        s.backspace();
        assert_eq!(s.text(), "a\nc");

        let mut s = session("ab\ncd");
        s.move_to(0, false);
        s.add_cursor(3);
        s.delete_forward();
        assert_eq!(s.text(), "b\nd");
    }

    #[test]
    fn selections_merge_when_overlapping() {
        let mut s = session("abcdef");
        s.select_range(0, 3);
        s.add_cursor(2);
        // Overlapping selections merge into one.
        assert_eq!(s.selections().len(), 1);
    }
}
