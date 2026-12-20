//! Flattened tree view state for the project explorer.
//!
//! The full file list is scanned once; collapsing a directory only filters
//! what is shown, so expanding is instant.

use std::collections::HashSet;

use rustcraft_project::FileEntry;

/// Which directories are collapsed.
#[derive(Default, Debug)]
pub struct TreeViewState {
    pub collapsed: HashSet<String>,
}

impl TreeViewState {
    pub fn is_collapsed(&self, relative_path: &str) -> bool {
        self.collapsed.contains(relative_path)
    }

    /// Toggle a directory and report its new expanded state.
    pub fn toggle(&mut self, relative_path: &str) -> bool {
        if self.collapsed.remove(relative_path) {
            true
        } else {
            self.collapsed.insert(relative_path.to_string());
            false
        }
    }

    pub fn clear(&mut self) {
        self.collapsed.clear();
    }
}

/// Entries visible with the current collapsed set.
pub fn visible_entries(entries: &[FileEntry], collapsed: &HashSet<String>) -> Vec<FileEntry> {
    entries
        .iter()
        .filter(|entry| ancestors_visible(&entry.relative_path, collapsed))
        .cloned()
        .collect()
}

/// True when no ancestor directory of `relative_path` is collapsed.
fn ancestors_visible(relative_path: &str, collapsed: &HashSet<String>) -> bool {
    let mut prefix = String::new();
    let parts: Vec<&str> = relative_path.split('/').collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        if collapsed.contains(&prefix) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, is_dir: bool) -> FileEntry {
        FileEntry {
            relative_path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            is_dir,
            depth: path.matches('/').count(),
        }
    }

    #[test]
    fn collapse_hides_children_only() {
        let entries = vec![
            entry("src", true),
            entry("src/main.rs", false),
            entry("src/lib.rs", false),
            entry("Cargo.toml", false),
        ];
        let mut collapsed = HashSet::new();
        assert_eq!(visible_entries(&entries, &collapsed).len(), 4);
        collapsed.insert("src".to_string());
        let visible = visible_entries(&entries, &collapsed);
        assert_eq!(visible.len(), 2);
        assert!(visible.iter().any(|e| e.relative_path == "src"));
        assert!(visible.iter().any(|e| e.relative_path == "Cargo.toml"));
    }

    #[test]
    fn toggle_reports_state() {
        let mut state = TreeViewState::default();
        assert!(!state.toggle("src")); // now collapsed
        assert!(state.is_collapsed("src"));
        assert!(state.toggle("src")); // expanded again
        assert!(!state.is_collapsed("src"));
    }
}
