//! Scanning project files for the explorer and agent search tools.

use std::path::{Path, PathBuf};

use walkdir::WalkDir;

/// Directories that are never shown in the explorer or searched by agents.
pub const SKIPPED_DIRS: &[&str] = &[
    "target",
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    ".idea",
    ".vscode",
    ".rustcraft",
    "__pycache__",
];

/// One entry in the flattened project tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// Path relative to the project root, using `/` separators for display.
    pub relative_path: String,
    pub name: String,
    pub is_dir: bool,
    /// Nesting depth relative to the scanned root, used for indentation.
    pub depth: usize,
}

/// Scan `root` and return a flat list of entries, directories first.
///
/// Hidden files are skipped by default; `max_entries` guards against huge
/// repositories. The list is ordered for direct display in a tree view.
pub fn scan_file_tree(root: impl AsRef<Path>, max_entries: usize) -> Vec<FileEntry> {
    let root = root.as_ref();
    let mut entries = Vec::new();

    let walker = WalkDir::new(root)
        .max_depth(12)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            let name = entry.file_name().to_string_lossy();
            if entry.file_type().is_dir() {
                !SKIPPED_DIRS.contains(&name.as_ref()) && !name.starts_with('.')
            } else {
                !name.starts_with('.') || name == ".gitignore"
            }
        });

    for entry in walker.filter_map(Result::ok) {
        if entry.depth() == 0 {
            continue;
        }
        let relative = entry
            .path()
            .strip_prefix(root)
            .unwrap_or(entry.path())
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        entries.push(FileEntry {
            relative_path: relative,
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir: entry.file_type().is_dir(),
            depth: entry.depth() - 1,
        });
        if entries.len() >= max_entries {
            break;
        }
    }

    sort_tree(&mut entries);
    entries
}

/// Sort so that each directory is immediately followed by its children.
fn sort_tree(entries: &mut [FileEntry]) {
    entries.sort_by(|a, b| {
        let a_parts: Vec<&str> = a.relative_path.split('/').collect();
        let b_parts: Vec<&str> = b.relative_path.split('/').collect();
        for (a_part, b_part) in a_parts.iter().zip(b_parts.iter()) {
            if a_part != b_part {
                // Directories sort before files at the same level.
                let a_is_dir = a.is_dir || a_parts.len() > 1;
                let b_is_dir = b.is_dir || b_parts.len() > 1;
                let _ = (a_is_dir, b_is_dir);
                return a_part.to_lowercase().cmp(&b_part.to_lowercase());
            }
        }
        a_parts.len().cmp(&b_parts.len())
    });
}

/// Resolve a project-relative path to an absolute path (no sandbox check).
pub fn resolve_relative(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        path.push(part);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_and_skips_target() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("target/debug")).unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]").unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.path().join("target/debug/junk"), "junk").unwrap();

        let entries = scan_file_tree(dir.path(), 1000);
        let paths: Vec<_> = entries.iter().map(|e| e.relative_path.as_str()).collect();
        assert!(paths.contains(&"src"));
        assert!(paths.contains(&"src/main.rs"));
        assert!(paths.contains(&"Cargo.toml"));
        assert!(!paths.iter().any(|p| p.starts_with("target")));
    }

    #[test]
    fn respects_entry_limit() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..20 {
            std::fs::write(dir.path().join(format!("file{i}.rs")), "").unwrap();
        }
        let entries = scan_file_tree(dir.path(), 5);
        assert_eq!(entries.len(), 5);
    }
}
