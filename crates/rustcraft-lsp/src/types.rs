//! Minimal LSP data types (only what RustCraft consumes).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Zero-based line and UTF-16 character offset, as defined by LSP.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

/// Half-open range in a text document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

/// A range inside a specific document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub uri: String,
    pub range: Range,
}

/// A compiler/linter diagnostic published by the server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub range: Range,
    /// 1 = error, 2 = warning, 3 = information, 4 = hint.
    #[serde(default)]
    pub severity: Option<i32>,
    #[serde(default)]
    pub source: Option<String>,
    pub message: String,
}

/// One completion suggestion.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub kind: Option<i32>,
    #[serde(default, rename = "insertText")]
    pub insert_text: Option<String>,
    #[serde(default, rename = "textEdit")]
    pub text_edit: Option<CompletionTextEdit>,
}

/// `textEdit` of a completion item (both plain and insert/replace forms).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionTextEdit {
    #[serde(rename = "newText")]
    pub new_text: String,
}

impl CompletionItem {
    /// Text to insert when the item is accepted.
    pub fn insertion(&self) -> Option<&str> {
        self.text_edit
            .as_ref()
            .map(|edit| edit.new_text.as_str())
            .or(self.insert_text.as_deref())
            .or(Some(self.label.as_str()))
    }
}

/// Convert a filesystem path to a `file://` URI.
pub fn path_to_uri(path: &Path) -> Result<String, ()> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_err(|_| ())?.join(path)
    };
    url::Url::from_file_path(&absolute)
        .map(|url| url.to_string())
        .map_err(|_| ())
}

/// Convert a `file://` URI back to a path.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    url::Url::parse(uri).ok()?.to_file_path().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("src").join("main.rs");
        let uri = path_to_uri(&path).unwrap();
        assert!(uri.starts_with("file://"));
        assert_eq!(uri_to_path(&uri), Some(path));
    }

    #[test]
    fn paths_with_spaces_are_encoded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my project").join("even odd.rs");
        let uri = path_to_uri(&path).unwrap();
        assert!(!uri.contains(' '), "uri must encode spaces: {uri}");
        assert_eq!(uri_to_path(&uri), Some(path));
    }

    #[test]
    fn completion_insertion_prefers_text_edit() {
        let item = CompletionItem {
            label: "println".into(),
            detail: None,
            kind: None,
            insert_text: Some("println".into()),
            text_edit: Some(CompletionTextEdit {
                new_text: "println!()".into(),
            }),
        };
        assert_eq!(item.insertion(), Some("println!()"));
    }
}
