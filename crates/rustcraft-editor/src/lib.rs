//! Rope-backed text document model for RustCraft.
//!
//! [`TextDocument`] stores text in a [`ropey::Rope`], so inserting and deleting
//! near the start of a large file stays cheap. Every mutation is recorded for
//! undo/redo. The type is UI-independent and unit tested.

use ropey::Rope;

pub mod highlight;
pub mod search;
pub mod session;

pub use highlight::{Span, TokenKind, highlight_rust};
pub use search::{Match, SearchOptions};
pub use session::{EditorSession, Selection};

/// Maximum number of undo steps kept per document.
pub const MAX_UNDO_STEPS: usize = 500;

/// One reversible edit.
#[derive(Clone, Debug)]
struct Edit {
    /// Character index where the edit happened.
    index: usize,
    /// Text that was removed.
    removed: String,
    /// Text that was inserted.
    inserted: String,
}

/// A text buffer with undo/redo.
///
/// Edits are recorded as undo groups. A single edit is a group of one; a
/// multi-cursor command opens a group so it undoes as one step.
#[derive(Clone, Debug)]
pub struct TextDocument {
    rope: Rope,
    undo_stack: Vec<Vec<Edit>>,
    redo_stack: Vec<Vec<Edit>>,
    /// Nesting depth of the currently open edit group.
    group_depth: usize,
}

impl Default for TextDocument {
    fn default() -> Self {
        Self::new()
    }
}

impl TextDocument {
    pub fn new() -> Self {
        Self {
            rope: Rope::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            group_depth: 0,
        }
    }

    pub fn from_text(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            group_depth: 0,
        }
    }

    /// Full text as a string.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// Number of characters.
    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    /// Number of lines (a trailing newline counts as an extra empty line,
    /// matching editors and compilers).
    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    /// Text of one line (without the trailing newline), 0-based.
    pub fn line(&self, line: usize) -> String {
        if line >= self.rope.len_lines() {
            return String::new();
        }
        self.rope.line(line).to_string()
    }

    /// Text between two character indices.
    pub fn slice(&self, start: usize, end: usize) -> String {
        let start = start.min(self.rope.len_chars());
        let end = end.min(self.rope.len_chars()).max(start);
        self.rope.slice(start..end).to_string()
    }

    /// Insert `text` at `char_index`.
    pub fn insert(&mut self, char_index: usize, text: &str) {
        self.replace(char_index, 0, text);
    }

    /// Remove `count` characters at `char_index`, returning them.
    pub fn remove(&mut self, char_index: usize, count: usize) -> String {
        let index = char_index.min(self.rope.len_chars());
        let count = count.min(self.rope.len_chars() - index);
        let removed = self.rope.slice(index..index + count).to_string();
        self.replace(index, count, "");
        removed
    }

    /// Replace `count` characters at `char_index` with `text`.
    pub fn replace(&mut self, char_index: usize, count: usize, text: &str) {
        let index = char_index.min(self.rope.len_chars());
        let count = count.min(self.rope.len_chars() - index);
        if count == 0 && text.is_empty() {
            return;
        }
        let removed = self.rope.slice(index..index + count).to_string();
        self.rope.remove(index..index + count);
        if !text.is_empty() {
            self.rope.insert(index, text);
        }
        self.record_edit(Edit {
            index,
            removed,
            inserted: text.to_string(),
        });
    }

    /// Append an edit to the current undo group (or start a new one).
    fn record_edit(&mut self, edit: Edit) {
        self.redo_stack.clear();
        if self.group_depth > 0 {
            if let Some(group) = self.undo_stack.last_mut() {
                group.push(edit);
                return;
            }
        }
        self.undo_stack.push(vec![edit]);
        self.trim_undo();
    }

    fn trim_undo(&mut self) {
        while self.undo_stack.len() > MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
    }

    /// Start grouping edits so they undo as one step. Nested calls are counted.
    pub fn begin_edit_group(&mut self) {
        if self.group_depth == 0 {
            self.redo_stack.clear();
            self.undo_stack.push(Vec::new());
        }
        self.group_depth += 1;
    }

    /// Close the current edit group.
    pub fn end_edit_group(&mut self) {
        if self.group_depth == 0 {
            return;
        }
        self.group_depth -= 1;
        if self.group_depth == 0 {
            if self.undo_stack.last().is_some_and(|group| group.is_empty()) {
                self.undo_stack.pop();
            }
            self.trim_undo();
        }
    }

    /// Apply a full new text from an external editor surface (e.g. a UI text
    /// widget that reports the whole buffer). The common prefix/suffix are
    /// kept, so the middle becomes one undoable edit.
    pub fn apply_ui_text(&mut self, new_text: &str) {
        let old = self.text();
        if old == new_text {
            return;
        }
        let old_bytes = old.as_bytes();
        let new_bytes = new_text.as_bytes();

        let mut prefix = 0;
        while prefix < old_bytes.len().min(new_bytes.len()) && old_bytes[prefix] == new_bytes[prefix]
        {
            prefix += 1;
        }
        while prefix > 0 && !old.is_char_boundary(prefix) {
            prefix -= 1;
        }

        let mut suffix = 0;
        while suffix < (old_bytes.len() - prefix).min(new_bytes.len() - prefix)
            && old_bytes[old_bytes.len() - 1 - suffix] == new_bytes[new_bytes.len() - 1 - suffix]
        {
            suffix += 1;
        }
        while suffix > 0
            && (!old.is_char_boundary(old.len() - suffix)
                || !new_text.is_char_boundary(new_text.len() - suffix))
        {
            suffix -= 1;
        }

        let removed = &old[prefix..old.len() - suffix];
        let inserted = &new_text[prefix..new_text.len() - suffix];
        let char_index = old[..prefix].chars().count();
        self.replace(char_index, removed.chars().count(), inserted);
    }

    /// Undo the last edit group; returns false when the stack is empty.
    pub fn undo(&mut self) -> bool {
        let Some(group) = self.undo_stack.pop() else {
            return false;
        };
        for edit in group.iter().rev() {
            let inserted_len = edit.inserted.chars().count();
            self.rope.remove(edit.index..edit.index + inserted_len);
            if !edit.removed.is_empty() {
                self.rope.insert(edit.index, &edit.removed);
            }
        }
        self.redo_stack.push(group);
        true
    }

    /// Redo the last undone edit group; returns false when the stack is empty.
    pub fn redo(&mut self) -> bool {
        let Some(group) = self.redo_stack.pop() else {
            return false;
        };
        for edit in &group {
            let removed_len = edit.removed.chars().count();
            self.rope.remove(edit.index..edit.index + removed_len);
            if !edit.inserted.is_empty() {
                self.rope.insert(edit.index, &edit.inserted);
            }
        }
        self.undo_stack.push(group);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Convert a character index to 0-based `(line, column)`.
    pub fn char_to_line_col(&self, char_index: usize) -> (usize, usize) {
        let index = char_index.min(self.rope.len_chars());
        let line = self.rope.char_to_line(index);
        let line_start = self.rope.line_to_char(line);
        (line, index - line_start)
    }

    /// Convert 0-based `(line, column)` to a character index.
    ///
    /// The column is clamped to the visible line length (excluding the line
    /// break) so moving the caret down from a long line never jumps to the
    /// next line.
    pub fn line_col_to_char(&self, line: usize, column: usize) -> usize {
        let line = line.min(self.rope.len_lines().saturating_sub(1));
        let line_start = self.rope.line_to_char(line);
        let visible_len = self
            .rope
            .line(line)
            .to_string()
            .trim_end_matches(['\n', '\r'])
            .chars()
            .count();
        line_start + column.min(visible_len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_roundtrip() {
        let mut doc = TextDocument::from_text("hello world");
        doc.insert(5, ",");
        assert_eq!(doc.text(), "hello, world");
        doc.remove(0, 7);
        assert_eq!(doc.text(), "world");
        doc.replace(0, 5, "RustCraft");
        assert_eq!(doc.text(), "RustCraft");
    }

    #[test]
    fn undo_redo_restores_states() {
        let mut doc = TextDocument::from_text("a");
        doc.insert(1, "bc");
        assert_eq!(doc.text(), "abc");
        assert!(doc.undo());
        assert_eq!(doc.text(), "a");
        assert!(doc.undo() == false);
        assert!(doc.redo());
        assert_eq!(doc.text(), "abc");
        assert!(!doc.can_redo());
    }

    #[test]
    fn edit_groups_undo_as_one_step() {
        let mut doc = TextDocument::from_text("one two three");
        doc.begin_edit_group();
        doc.replace(0, 3, "1"); // "1 two three"
        doc.replace(2, 3, "2"); // "1 2 three"
        doc.replace(4, 5, "3"); // "1 2 3"
        doc.end_edit_group();
        assert_eq!(doc.text(), "1 2 3");
        assert!(doc.undo());
        assert_eq!(doc.text(), "one two three");
        assert!(doc.redo());
        assert_eq!(doc.text(), "1 2 3");
    }

    #[test]
    fn ui_text_updates_are_minimal_edits() {
        let mut doc = TextDocument::from_text("fn main() {}\n");
        doc.apply_ui_text("fn main() { println!(\"hi\"); }\n");
        assert_eq!(doc.text(), "fn main() { println!(\"hi\"); }\n");
        assert!(doc.undo());
        assert_eq!(doc.text(), "fn main() {}\n");

        // No-op updates must not create undo entries.
        let before = doc.can_undo();
        doc.apply_ui_text("fn main() {}\n");
        assert_eq!(doc.can_undo(), before);
    }

    #[test]
    fn handles_multibyte_text() {
        let mut doc = TextDocument::from_text("héllo wörld");
        doc.apply_ui_text("héllo beautiful wörld");
        assert_eq!(doc.text(), "héllo beautiful wörld");
        assert!(doc.undo());
        assert_eq!(doc.text(), "héllo wörld");
        let (line, col) = doc.char_to_line_col(7);
        assert_eq!((line, col), (0, 7));
        assert_eq!(doc.line_col_to_char(0, 7), 7);
    }

    #[test]
    fn line_indexing() {
        let doc = TextDocument::from_text("one\ntwo\nthree");
        assert_eq!(doc.len_lines(), 3);
        assert_eq!(doc.line(1), "two\n");
        assert_eq!(doc.char_to_line_col(5), (1, 1));
        assert_eq!(doc.line_col_to_char(2, 0), 8);
    }
}
