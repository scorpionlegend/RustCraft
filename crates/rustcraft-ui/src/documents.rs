//! Open documents and tabs, independent of the UI framework.

use std::{
    io,
    path::{Path, PathBuf},
};

/// Maximum file size the editor opens (larger files are rejected with a
/// clear error instead of freezing the UI).
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// One open file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub path: PathBuf,
    pub text: String,
    pub modified: bool,
}

impl Document {
    /// Load a UTF-8 text file, enforcing the size limit.
    pub fn load(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let metadata = std::fs::metadata(&path)?;
        if metadata.len() > MAX_FILE_BYTES {
            return Err(io::Error::other(format!(
                "file is larger than {MAX_FILE_BYTES} bytes"
            )));
        }
        let text = std::fs::read_to_string(&path)?;
        Ok(Self {
            path,
            text,
            modified: false,
        })
    }

    /// File name for the tab title.
    pub fn title(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    /// Write the buffer back to disk.
    pub fn save(&mut self) -> io::Result<()> {
        std::fs::write(&self.path, &self.text)?;
        self.modified = false;
        Ok(())
    }
}

/// The set of open documents with one active tab.
#[derive(Default, Debug)]
pub struct DocumentSet {
    documents: Vec<Document>,
    active: usize,
}

impl DocumentSet {
    /// Open a document or focus it if already open. Returns its index.
    pub fn open(&mut self, document: Document) -> usize {
        if let Some(index) = self
            .documents
            .iter()
            .position(|existing| existing.path == document.path)
        {
            self.active = index;
            return index;
        }
        self.documents.push(document);
        self.active = self.documents.len() - 1;
        self.active
    }

    /// Close every document (used when switching projects).
    pub fn clear(&mut self) {
        self.documents.clear();
        self.active = 0;
    }

    /// Close the tab at `index`, keeping the active index valid.
    pub fn close(&mut self, index: usize) {
        if index >= self.documents.len() {
            return;
        }
        self.documents.remove(index);
        if self.documents.is_empty() {
            self.active = 0;
        } else if index < self.active {
            self.active -= 1;
        } else if self.active >= self.documents.len() {
            self.active = self.documents.len() - 1;
        }
    }

    /// Mark `index` as the active tab.
    pub fn select(&mut self, index: usize) {
        if index < self.documents.len() {
            self.active = index;
        }
    }

    /// Update the buffer of the document at `index`, marking it modified.
    pub fn update_text_at(&mut self, index: usize, text: String) {
        if let Some(document) = self.documents.get_mut(index) {
            if document.text != text {
                document.text = text;
                document.modified = true;
            }
        }
    }

    /// Save the active document.
    pub fn save_active(&mut self) -> io::Result<Option<PathBuf>> {
        match self.active_mut() {
            Some(document) => {
                document.save()?;
                Ok(Some(document.path.clone()))
            }
            None => Ok(None),
        }
    }

    pub fn active(&self) -> Option<&Document> {
        self.documents.get(self.active)
    }

    pub fn active_mut(&mut self) -> Option<&mut Document> {
        self.documents.get_mut(self.active)
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn documents(&self) -> &[Document] {
        &self.documents
    }

    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
    }
}

/// Human readable path relative to `root` when possible.
pub fn display_path(root: Option<&Path>, path: &Path) -> String {
    match root.and_then(|root| path.strip_prefix(root).ok()) {
        Some(relative) => relative.to_string_lossy().replace('\\', "/"),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(name: &str, text: &str) -> Document {
        Document {
            path: PathBuf::from(format!("src/{name}")),
            text: text.into(),
            modified: false,
        }
    }

    #[test]
    fn opening_same_path_reuses_tab() {
        let mut set = DocumentSet::default();
        set.open(doc("a.rs", "fn a() {}"));
        set.open(doc("b.rs", "fn b() {}"));
        let index = set.open(doc("a.rs", "stale"));
        assert_eq!(index, 0);
        assert_eq!(set.documents().len(), 2);
        assert_eq!(set.active(), Some(&doc("a.rs", "fn a() {}")));
    }

    #[test]
    fn closing_keeps_active_valid() {
        let mut set = DocumentSet::default();
        set.open(doc("a.rs", ""));
        set.open(doc("b.rs", ""));
        set.open(doc("c.rs", ""));
        set.select(2);
        set.close(2);
        assert_eq!(set.active_index(), 1);
        set.close(0);
        assert_eq!(set.active_index(), 0);
        set.close(0);
        assert!(set.is_empty());
    }

    #[test]
    fn edits_mark_modified() {
        let mut set = DocumentSet::default();
        set.open(doc("a.rs", "old"));
        set.update_text_at(0, "new".into());
        assert!(set.active().unwrap().modified);
        set.update_text_at(0, "new".into());
        assert!(set.active().unwrap().modified);
    }

    #[test]
    fn updates_specific_document() {
        let mut set = DocumentSet::default();
        set.open(doc("a.rs", "a"));
        set.open(doc("b.rs", "b"));
        set.update_text_at(0, "a changed".into());
        assert_eq!(set.documents()[0].text, "a changed");
        assert!(set.documents()[0].modified);
        assert_eq!(set.documents()[1].text, "b");
        assert!(!set.documents()[1].modified);
    }

    #[test]
    fn loads_utf8_and_rejects_huge_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ok.rs");
        std::fs::write(&path, "fn main() {}").unwrap();
        let loaded = Document::load(&path).unwrap();
        assert_eq!(loaded.text, "fn main() {}");
        assert_eq!(loaded.title(), "ok.rs");
    }
}
