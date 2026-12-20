//! Unified diffs for the working tree and the index.

use std::path::Path;

use git2::{DiffFormat, DiffOptions};

use crate::repo::{GitError, GitRepo};

impl GitRepo {
    /// Produce a unified diff as text.
    ///
    /// `staged` selects index-vs-HEAD; otherwise workdir-vs-index (including
    /// untracked files). `path` limits the diff to a single file.
    pub fn diff(&self, staged: bool, path: Option<&Path>) -> Result<String, GitError> {
        let mut options = DiffOptions::new();
        options
            .context_lines(3)
            .include_untracked(true)
            .recurse_untracked_dirs(true);
        if let Some(path) = path {
            options.pathspec(path);
        }

        let diff = if staged {
            let head_tree = self
                .repo
                .head()
                .ok()
                .and_then(|head| head.peel_to_tree().ok());
            let index = self.repo.index()?;
            self.repo
                .diff_tree_to_index(head_tree.as_ref(), Some(&index), Some(&mut options))?
        } else {
            self.repo
                .diff_index_to_workdir(None, Some(&mut options))?
        };

        let mut out = String::new();
        diff.print(DiffFormat::Patch, |_delta, _hunk, line| {
            // Prefix patch lines with their origin, keep headers untouched.
            match line.origin() {
                '+' | '-' | ' ' => out.push(line.origin()),
                _ => {}
            }
            out.push_str(std::str::from_utf8(line.content()).unwrap_or_default());
            true
        })?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_diff_shows_index_changes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = GitRepo::init(dir.path()).unwrap();
        std::fs::write(dir.path().join("lib.rs"), "pub fn answer() -> u32 { 41 }\n").unwrap();
        let mut index = repo.repo.index().unwrap();
        index.add_path(Path::new("lib.rs")).unwrap();
        index.write().unwrap();

        let diff = repo.diff(true, None).unwrap();
        assert!(diff.contains("+pub fn answer() -> u32 { 41 }"), "diff: {diff}");

        std::fs::write(dir.path().join("lib.rs"), "pub fn answer() -> u32 { 42 }\n").unwrap();
        let working = repo.diff(false, Some(Path::new("lib.rs"))).unwrap();
        assert!(working.contains("-pub fn answer() -> u32 { 41 }"), "diff: {working}");
        assert!(working.contains("+pub fn answer() -> u32 { 42 }"), "diff: {working}");
    }
}
