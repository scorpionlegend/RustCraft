//! Open documents and tabs, independent of the UI framework.
//!
//! Each document wraps an [`EditorSession`] (rope buffer, caret, selection)
//! and tracks the on-disk identity (modification time + length) so external
//! changes can be detected.

use std::{
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use rustcraft_editor::{EditorSession, TextDocument};

/// Maximum file size the editor opens (larger files are rejected with a
/// clear error instead of freezing the UI).
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// Identity of a file on disk, used to detect external modifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskStamp {
    modified: Option<SystemTime>,
    len: u64,
}

impl DiskStamp {
    /// Read the current stamp of `path`.
    pub fn read(path: &Path) -> io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        Ok(Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    }
}

/// Relationship between a document and its file on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskState {
    Unchanged,
    Changed,
    Deleted,
}

/// One open file.
#[derive(Debug)]
pub struct Document {
    pub path: PathBuf,
    pub session: EditorSession,
    pub modified: bool,
    disk: Option<DiskStamp>,
    /// The file changed on disk while the buffer had unsaved edits.
    pub disk_conflict: bool,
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
        let disk = DiskStamp::read(&path).ok();
        Ok(Self {
            path,
            session: EditorSession::new(TextDocument::from_text(&text)),
            modified: false,
            disk,
            disk_conflict: false,
        })
    }

    /// File name for the tab title.
    pub fn title(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    /// Current buffer contents.
    pub fn text(&self) -> String {
        self.session.text()
    }

    /// Write the buffer to disk and refresh the disk stamp.
    pub fn save(&mut self) -> io::Result<()> {
        std::fs::write(&self.path, self.session.text())?;
        self.modified = false;
        self.disk_conflict = false;
        self.disk = DiskStamp::read(&self.path).ok();
        Ok(())
    }

    /// Discard buffer changes and read the file again.
    pub fn reload(&mut self) -> io::Result<()> {
        let text = std::fs::read_to_string(&self.path)?;
        self.session = EditorSession::new(TextDocument::from_text(&text));
        self.modified = false;
        self.disk_conflict = false;
        self.disk = DiskStamp::read(&self.path).ok();
        Ok(())
    }

    /// Compare the recorded stamp with the file's current state.
    pub fn disk_state(&self) -> DiskState {
        let Some(recorded) = self.disk else {
            return DiskState::Unchanged;
        };
        match DiskStamp::read(&self.path) {
            Ok(current) if current == recorded => DiskState::Unchanged,
            Ok(_) => DiskState::Changed,
            Err(err) if err.kind() == io::ErrorKind::NotFound => DiskState::Deleted,
            Err(_) => DiskState::Unchanged,
        }
    }
}

/// The set of open documents with one active tab.
#[derive(Default, Debug)]
pub struct DocumentSet {
    documents: Vec<Document>,
    active: usize,
}

/// What one external-change check found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExternalChanges {
    /// Clean documents that were reloaded from disk.
    pub reloaded: Vec<PathBuf>,
    /// Documents with unsaved edits whose file changed on disk.
    pub conflicts: Vec<PathBuf>,
    /// Documents whose file disappeared.
    pub deleted: Vec<PathBuf>,
}

impl ExternalChanges {
    pub fn is_empty(&self) -> bool {
        self.reloaded.is_empty() && self.conflicts.is_empty() && self.deleted.is_empty()
    }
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

    /// Save the active document.
    pub fn save_active(&mut self) -> io::Result<Option<PathBuf>> {
        match self.documents.get_mut(self.active) {
            Some(document) => {
                document.save()?;
                Ok(Some(document.path.clone()))
            }
            None => Ok(None),
        }
    }

    /// Reload the active document from disk.
    pub fn reload_active(&mut self) -> io::Result<Option<PathBuf>> {
        match self.documents.get_mut(self.active) {
            Some(document) => {
                document.reload()?;
                Ok(Some(document.path.clone()))
            }
            None => Ok(None),
        }
    }

    /// Undo in the active document; true when something changed.
    pub fn undo_active(&mut self) -> bool {
        match self.documents.get_mut(self.active) {
            Some(document) => {
                let changed = document.session.undo();
                if changed {
                    document.modified = true;
                }
                changed
            }
            None => false,
        }
    }

    /// Redo in the active document; true when something changed.
    pub fn redo_active(&mut self) -> bool {
        match self.documents.get_mut(self.active) {
            Some(document) => {
                let changed = document.session.redo();
                if changed {
                    document.modified = true;
                }
                changed
            }
            None => false,
        }
    }

    /// Detect external file changes.
    ///
    /// Clean documents are reloaded automatically; documents with unsaved
    /// edits are flagged as conflicts and left untouched.
    pub fn check_external_changes(&mut self) -> ExternalChanges {
        let mut changes = ExternalChanges::default();
        for document in &mut self.documents {
            if document.disk_conflict {
                continue;
            }
            match document.disk_state() {
                DiskState::Unchanged => {}
                DiskState::Changed => {
                    if document.modified {
                        document.disk_conflict = true;
                        changes.conflicts.push(document.path.clone());
                    } else if document.reload().is_ok() {
                        changes.reloaded.push(document.path.clone());
                    }
                }
                DiskState::Deleted => {
                    document.disk_conflict = true;
                    changes.deleted.push(document.path.clone());
                }
            }
        }
        changes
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
            session: EditorSession::from_text(text),
            modified: false,
            disk: None,
            disk_conflict: false,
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
        assert_eq!(set.active().unwrap().text(), "fn a() {}");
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
    fn edits_are_undoable_through_the_session() {
        let mut set = DocumentSet::default();
        set.open(doc("a.rs", "old"));
        {
            let document = set.active_mut().unwrap();
            document.session.select_all();
            document.session.insert_text("new");
            document.modified = true;
        }
        assert_eq!(set.active().unwrap().text(), "new");
        set.active_mut().unwrap().session.undo();
        assert_eq!(set.active().unwrap().text(), "old");
    }

    #[test]
    fn saves_and_reloads_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        std::fs::write(&path, "fn main() {}\n").unwrap();

        let mut set = DocumentSet::default();
        set.open(Document::load(&path).unwrap());
        {
            let document = set.active_mut().unwrap();
            document.session.select_all();
            document.session.insert_text("fn main() { println!(\"hi\"); }\n");
        }
        set.save_active().unwrap();

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "fn main() { println!(\"hi\"); }\n"
        );
        assert!(!set.active().unwrap().modified);

        std::fs::write(&path, "fn main() { /* external, longer */ }\n").unwrap();
        set.reload_active().unwrap();
        assert_eq!(
            set.active().unwrap().text(),
            "fn main() { /* external, longer */ }\n"
        );
    }

    #[test]
    fn detects_external_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.rs");
        std::fs::write(&path, "v1").unwrap();

        let mut set = DocumentSet::default();
        set.open(Document::load(&path).unwrap());

        // Clean document: auto reload.
        std::fs::write(&path, "version two").unwrap();
        let changes = set.check_external_changes();
        assert_eq!(changes.reloaded, vec![path.clone()]);
        assert_eq!(set.active().unwrap().text(), "version two");

        // Dirty document: conflict, buffer preserved.
        {
            let document = set.active_mut().unwrap();
            document.session.move_to(usize::MAX, false);
            document.session.insert_text(" my unsaved edit");
            document.modified = true;
        }
        let dirty_text = set.active().unwrap().text();
        std::fs::write(&path, "version three from outside").unwrap();
        let changes = set.check_external_changes();
        assert_eq!(changes.conflicts, vec![path.clone()]);
        assert_eq!(set.active().unwrap().text(), dirty_text);
        assert!(set.active().unwrap().disk_conflict);

        set.save_active().unwrap();
        assert!(!set.active().unwrap().disk_conflict);
        assert!(set.check_external_changes().is_empty());
    }

    #[test]
    fn loads_utf8_and_reports_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ok.rs");
        std::fs::write(&path, "fn main() {}").unwrap();
        let loaded = Document::load(&path).unwrap();
        assert_eq!(loaded.text(), "fn main() {}");
        assert_eq!(loaded.title(), "ok.rs");
        assert!(Document::load(dir.path().join("missing.rs")).is_err());
    }
}
