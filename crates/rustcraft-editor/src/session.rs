//! Caret, selection and editing commands on top of [`TextDocument`].
//!
//! UI independent and fully unit tested; the Slint code view renders the
//! result and forwards key events.

use crate::TextDocument;

/// An editing session: one document plus caret and selection anchor.
#[derive(Clone, Debug)]
pub struct EditorSession {
    document: TextDocument,
    /// Caret position in characters.
    caret: usize,
    /// Selection anchor; `None` when nothing is selected.
    anchor: Option<usize>,
}

impl EditorSession {
    pub fn new(document: TextDocument) -> Self {
        Self {
            document,
            caret: 0,
            anchor: None,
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

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// 0-based `(line, column)` of the caret.
    pub fn caret_line_col(&self) -> (usize, usize) {
        self.document.char_to_line_col(self.caret)
    }

    /// Normalized selection `(start, end)` in characters.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        if anchor == self.caret {
            return None;
        }
        Some(if anchor < self.caret {
            (anchor, self.caret)
        } else {
            (self.caret, anchor)
        })
    }

    pub fn has_selection(&self) -> bool {
        self.selection().is_some()
    }

    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        Some(self.document.slice(start, end))
    }

    /// Move the caret to `index`, optionally extending the selection.
    pub fn move_to(&mut self, index: usize, extend: bool) {
        let target = index.min(self.document.len_chars());
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.caret);
            }
        } else {
            self.anchor = None;
        }
        self.caret = target;
    }

    /// Place the caret at a line/column (mouse click), extending if requested.
    pub fn move_to_line_col(&mut self, line: usize, column: usize, extend: bool) {
        let index = self.document.line_col_to_char(line, column);
        self.move_to(index, extend);
    }

    /// Set an explicit selection range (used by find).
    pub fn select_range(&mut self, start: usize, end: usize) {
        let len = self.document.len_chars();
        self.anchor = Some(start.min(len));
        self.caret = end.min(len);
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.caret = self.document.len_chars();
    }

    /// Remove the selected text; true when something was removed.
    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else {
            return false;
        };
        self.document.remove(start, end - start);
        self.caret = start;
        self.anchor = None;
        true
    }

    /// Insert text at the caret (replacing the selection as one undo step).
    pub fn insert_text(&mut self, text: &str) {
        match self.selection() {
            Some((start, end)) => {
                self.document.replace(start, end - start, text);
                self.caret = start + text.chars().count();
                self.anchor = None;
            }
            None => {
                self.document.insert(self.caret, text);
                self.caret += text.chars().count();
            }
        }
    }

    /// Insert a newline, keeping the current line's indentation.
    pub fn insert_newline(&mut self) {
        let (line, _) = self.caret_line_col();
        let current = self.document.line(line);
        let indent: String = current
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let insert = format!("\n{indent}");
        self.insert_text(&insert);
    }

    /// Delete the character before the caret (or the selection).
    pub fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.caret > 0 {
            self.document.remove(self.caret - 1, 1);
            self.caret -= 1;
        }
    }

    /// Delete the character after the caret (or the selection).
    pub fn delete_forward(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.caret < self.document.len_chars() {
            self.document.remove(self.caret, 1);
        }
    }

    pub fn move_left(&mut self, extend: bool) {
        if !extend {
            if let Some((start, _)) = self.selection() {
                self.move_to(start, false);
                return;
            }
        }
        self.move_to(self.caret.saturating_sub(1), extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend {
            if let Some((_, end)) = self.selection() {
                self.move_to(end, false);
                return;
            }
        }
        self.move_to(self.caret + 1, extend);
    }

    pub fn move_up(&mut self, extend: bool) {
        let (line, column) = self.caret_line_col();
        if line == 0 {
            self.move_to(0, extend);
            return;
        }
        self.move_to_line_col(line - 1, column, extend);
    }

    pub fn move_down(&mut self, extend: bool) {
        let (line, column) = self.caret_line_col();
        if line + 1 >= self.document.len_lines() {
            self.move_to(self.document.len_chars(), extend);
            return;
        }
        self.move_to_line_col(line + 1, column, extend);
    }

    pub fn move_page(&mut self, lines: usize, down: bool, extend: bool) {
        let (line, column) = self.caret_line_col();
        let target = if down {
            (line + lines).min(self.document.len_lines().saturating_sub(1))
        } else {
            line.saturating_sub(lines)
        };
        self.move_to_line_col(target, column, extend);
    }

    pub fn move_home(&mut self, extend: bool) {
        let (line, _) = self.caret_line_col();
        self.move_to_line_col(line, 0, extend);
    }

    pub fn move_end(&mut self, extend: bool) {
        let (line, _) = self.caret_line_col();
        let len = self.document.line(line).trim_end_matches(['\n', '\r']).chars().count();
        self.move_to_line_col(line, len, extend);
    }

    pub fn move_document_start(&mut self, extend: bool) {
        self.move_to(0, extend);
    }

    pub fn move_document_end(&mut self, extend: bool) {
        self.move_to(self.document.len_chars(), extend);
    }

    pub fn undo(&mut self) -> bool {
        if self.document.undo() {
            self.caret = self.caret.min(self.document.len_chars());
            self.anchor = None;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.document.redo() {
            self.caret = self.caret.min(self.document.len_chars());
            self.anchor = None;
            true
        } else {
            false
        }
    }

    /// Per-line selection ranges for rendering: `(line, start column, end column)`.
    pub fn selection_line_ranges(&self) -> Vec<(usize, usize, usize)> {
        let Some((start, end)) = self.selection() else {
            return Vec::new();
        };
        let (start_line, start_col) = self.document.char_to_line_col(start);
        let (end_line, end_col) = self.document.char_to_line_col(end);
        let mut ranges = Vec::new();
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
            let to = if line == end_line {
                end_col
            } else {
                line_len
            };
            ranges.push((line, from, to.max(from)));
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
}
