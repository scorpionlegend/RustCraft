//! Local repository operations backed by libgit2 (`git2`).

use std::path::{Path, PathBuf};

use git2::{
    BranchType, IndexAddOption, ObjectType, Repository, RepositoryInitOptions, Signature, Sort,
    Status, StatusOptions, build::CheckoutBuilder,
};

use crate::types::{BranchInfo, CommitInfo, FileState, FileStatus, RepoStatus};

/// Errors from Git integration.
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error(transparent)]
    Git(#[from] git2::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("not a git repository: {0}")]
    NotARepository(PathBuf),
    #[error("nothing to commit")]
    NothingToCommit,
    #[error("commit message must not be empty")]
    EmptyMessage,
    #[error("git command failed: {0}")]
    CommandFailed(String),
}

/// An open Git repository.
pub struct GitRepo {
    pub(crate) repo: Repository,
    pub(crate) workdir: PathBuf,
}

impl GitRepo {
    /// Open the repository containing `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, GitError> {
        let path = path.as_ref();
        let repo = Repository::discover(path)
            .map_err(|_| GitError::NotARepository(path.to_path_buf()))?;
        let workdir = repo
            .workdir()
            .ok_or_else(|| GitError::NotARepository(path.to_path_buf()))?
            .to_path_buf();
        Ok(Self { repo, workdir })
    }

    /// Initialize a new repository with `main` as the default branch.
    pub fn init(path: impl AsRef<Path>) -> Result<Self, GitError> {
        let path = path.as_ref();
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repo = Repository::init_opts(path, &options)?;
        let workdir = repo
            .workdir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.to_path_buf());
        Ok(Self { repo, workdir })
    }

    /// Whether `path` is inside a Git repository.
    pub fn is_repository(path: impl AsRef<Path>) -> bool {
        Repository::discover(path).is_ok()
    }

    /// Working directory of the repository.
    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    /// Name of the checked out branch (or `detached HEAD`).
    pub fn current_branch(&self) -> Option<String> {
        if let Ok(head) = self.repo.head() {
            if head.is_branch() {
                return head.shorthand().map(str::to_string);
            }
            return Some("detached HEAD".into());
        }
        // Unborn branch: HEAD is symbolic but has no commits yet.
        self.repo
            .find_reference("HEAD")
            .ok()
            .and_then(|reference| reference.symbolic_target().map(str::to_string))
            .map(|target| target.trim_start_matches("refs/heads/").to_string())
    }

    /// Working tree + index status, with upstream ahead/behind counts.
    pub fn status(&self) -> Result<RepoStatus, GitError> {
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .renames_head_to_index(true)
            .include_ignored(false);
        let statuses = self.repo.statuses(Some(&mut options))?;

        let mut files = Vec::new();
        for entry in statuses.iter() {
            let Some(path) = entry.path() else { continue };
            let path = path.replace('\\', "/");
            let status = entry.status();

            let mut push = |state: FileState, staged: bool| {
                files.push(FileStatus {
                    path: path.clone(),
                    state,
                    staged,
                });
            };

            if status.contains(Status::CONFLICTED) {
                push(FileState::Conflicted, false);
                continue;
            }

            // Index (staged) changes.
            if status.contains(Status::INDEX_NEW) {
                push(FileState::Added, true);
            } else if status.contains(Status::INDEX_MODIFIED) {
                push(FileState::Modified, true);
            } else if status.contains(Status::INDEX_DELETED) {
                push(FileState::Deleted, true);
            } else if status.contains(Status::INDEX_RENAMED) {
                push(FileState::Renamed, true);
            } else if status.contains(Status::INDEX_TYPECHANGE) {
                push(FileState::TypeChanged, true);
            }

            // Working tree (unstaged) changes.
            if status.contains(Status::WT_NEW) {
                push(FileState::Untracked, false);
            } else if status.contains(Status::WT_MODIFIED) {
                push(FileState::Modified, false);
            } else if status.contains(Status::WT_DELETED) {
                push(FileState::Deleted, false);
            } else if status.contains(Status::WT_RENAMED) {
                push(FileState::Renamed, false);
            } else if status.contains(Status::WT_TYPECHANGE) {
                push(FileState::TypeChanged, false);
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path).then(b.staged.cmp(&a.staged)));

        let (upstream, ahead, behind) = self.upstream_info();
        Ok(RepoStatus {
            branch: self.current_branch(),
            upstream,
            ahead,
            behind,
            files,
        })
    }

    /// Upstream display name and ahead/behind counts.
    fn upstream_info(&self) -> (Option<String>, usize, usize) {
        let Ok(head) = self.repo.head() else {
            return (None, 0, 0);
        };
        let Some(head_name) = head.name() else {
            return (None, 0, 0);
        };
        let Ok(upstream) = self.repo.branch_upstream_name(head_name) else {
            return (None, 0, 0);
        };
        let Some(upstream_name) = upstream.as_str() else {
            return (None, 0, 0);
        };
        let display = upstream_name
            .strip_prefix("refs/remotes/")
            .unwrap_or(upstream_name)
            .to_string();
        let Some(local_oid) = head.target() else {
            return (Some(display), 0, 0);
        };
        let Ok(upstream_ref) = self.repo.find_reference(upstream_name) else {
            return (Some(display), 0, 0);
        };
        let Some(upstream_oid) = upstream_ref.target() else {
            return (Some(display), 0, 0);
        };
        let (ahead, behind) = self
            .repo
            .graph_ahead_behind(local_oid, upstream_oid)
            .unwrap_or((0, 0));
        (Some(display), ahead, behind)
    }

    /// Stage one path.
    pub fn stage(&self, path: &str) -> Result<(), GitError> {
        let mut index = self.repo.index()?;
        index.add_path(Path::new(path))?;
        index.write()?;
        Ok(())
    }

    /// Stage every change (including untracked files and deletions).
    pub fn stage_all(&self) -> Result<(), GitError> {
        let mut index = self.repo.index()?;
        index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
        index.update_all(["*"].iter(), None)?;
        index.write()?;
        Ok(())
    }

    /// Unstage one path.
    pub fn unstage(&self, path: &str) -> Result<(), GitError> {
        match self.repo.head().ok().and_then(|head| head.peel(ObjectType::Commit).ok()) {
            Some(head) => {
                self.repo
                    .reset_default(Some(&head), [Path::new(path)])?;
            }
            None => {
                let mut index = self.repo.index()?;
                index.remove_path(Path::new(path))?;
                index.write()?;
            }
        }
        Ok(())
    }

    /// Unstage everything.
    pub fn unstage_all(&self) -> Result<(), GitError> {
        match self.repo.head().ok().and_then(|head| head.peel(ObjectType::Commit).ok()) {
            Some(head) => {
                self.repo.reset_default(Some(&head), ["*"])?;
            }
            None => {
                let mut index = self.repo.index()?;
                index.clear()?;
                index.write()?;
            }
        }
        Ok(())
    }

    /// Commit the index and return the new commit id.
    pub fn commit(&self, message: &str) -> Result<String, GitError> {
        if message.trim().is_empty() {
            return Err(GitError::EmptyMessage);
        }
        let mut index = self.repo.index()?;
        let tree_oid = index.write_tree()?;
        let tree = self.repo.find_tree(tree_oid)?;

        let parent = self
            .repo
            .head()
            .ok()
            .and_then(|head| head.peel_to_commit().ok());
        match &parent {
            Some(parent) if parent.tree_id() == tree_oid => {
                return Err(GitError::NothingToCommit);
            }
            None if tree.iter().next().is_none() => {
                return Err(GitError::NothingToCommit);
            }
            _ => {}
        }

        let signature = self
            .repo
            .signature()
            .or_else(|_| Signature::now("RustCraft", "rustcraft@localhost"))?;
        let parents: Vec<&git2::Commit> = parent.iter().collect();
        let oid = self.repo.commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parents,
        )?;
        Ok(oid.to_string())
    }

    /// Recent commits, newest first.
    pub fn history(&self, limit: usize) -> Result<Vec<CommitInfo>, GitError> {
        if self.repo.head().is_err() {
            return Ok(Vec::new());
        }
        let mut walk = self.repo.revwalk()?;
        walk.push_head()?;
        walk.set_sorting(Sort::TIME)?;
        let mut commits = Vec::new();
        for oid in walk.take(limit) {
            let Ok(oid) = oid else { continue };
            let Ok(commit) = self.repo.find_commit(oid) else {
                continue;
            };
            commits.push(CommitInfo {
                id: commit.id().to_string(),
                summary: commit.summary().unwrap_or_default().to_string(),
                author: commit.author().name().unwrap_or("unknown").to_string(),
                time_ms: commit.time().seconds() * 1000,
            });
        }
        Ok(commits)
    }

    /// Local and remote branches.
    pub fn branches(&self) -> Result<Vec<BranchInfo>, GitError> {
        let mut branches = Vec::new();
        for branch_type in [BranchType::Local, BranchType::Remote] {
            for item in self.repo.branches(Some(branch_type))? {
                let (branch, _) = item?;
                if let Some(name) = branch.name()? {
                    branches.push(BranchInfo {
                        name: name.to_string(),
                        is_head: branch.is_head(),
                        is_remote: branch_type == BranchType::Remote,
                    });
                }
            }
        }
        branches.sort_by(|a, b| {
            a.is_remote
                .cmp(&b.is_remote)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(branches)
    }

    /// Create a branch at HEAD without switching to it.
    pub fn create_branch(&self, name: &str) -> Result<(), GitError> {
        let head = self.repo.head()?.peel_to_commit()?;
        self.repo.branch(name, &head, false)?;
        Ok(())
    }

    /// Check out an existing local branch.
    pub fn checkout(&self, name: &str) -> Result<(), GitError> {
        let branch = self.repo.find_branch(name, BranchType::Local)?;
        let reference = branch.into_reference();
        let object = reference.peel(ObjectType::Tree)?;
        self.repo
            .checkout_tree(&object, Some(CheckoutBuilder::new().safe()))?;
        self.repo.set_head(
            reference
                .name()
                .ok_or_else(|| GitError::CommandFailed("invalid branch reference".into()))?,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::FileState;

    fn repo_with_identity() -> (tempfile::TempDir, GitRepo) {
        let dir = tempfile::tempdir().unwrap();
        let repo = GitRepo::init(dir.path()).unwrap();
        {
            let mut config = repo.repo.config().unwrap();
            config.set_str("user.name", "RustCraft Test").unwrap();
            config.set_str("user.email", "test@rustcraft.dev").unwrap();
        }
        (dir, repo)
    }

    #[test]
    fn full_local_workflow() {
        let (dir, repo) = repo_with_identity();
        assert_eq!(repo.status().unwrap().branch.as_deref(), Some("main"));

        std::fs::write(dir.path().join("hello.txt"), "hello\n").unwrap();
        let status = repo.status().unwrap();
        assert!(status
            .files
            .iter()
            .any(|f| f.path == "hello.txt" && f.state == FileState::Untracked && !f.staged));

        repo.stage("hello.txt").unwrap();
        let status = repo.status().unwrap();
        assert!(status
            .files
            .iter()
            .any(|f| f.path == "hello.txt" && f.state == FileState::Added && f.staged));

        let oid = repo.commit("initial commit").unwrap();
        assert_eq!(oid.len(), 40);
        assert!(repo.status().unwrap().is_clean());

        let history = repo.history(10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].summary, "initial commit");
        assert_eq!(history[0].author, "RustCraft Test");

        std::fs::write(dir.path().join("hello.txt"), "hello world\n").unwrap();
        let diff = repo.diff(false, Some(Path::new("hello.txt"))).unwrap();
        assert!(diff.contains("+hello world"), "diff was: {diff}");
    }

    #[test]
    fn branches_and_checkout() {
        let (dir, repo) = repo_with_identity();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        repo.stage_all().unwrap();
        repo.commit("first").unwrap();

        repo.create_branch("feature").unwrap();
        let branches = repo.branches().unwrap();
        assert!(branches.iter().any(|b| b.name == "feature" && !b.is_head));

        repo.checkout("feature").unwrap();
        assert_eq!(repo.status().unwrap().branch.as_deref(), Some("feature"));
    }

    #[test]
    fn rejects_empty_commit() {
        let (_dir, repo) = repo_with_identity();
        assert!(matches!(
            repo.commit("   "),
            Err(GitError::EmptyMessage)
        ));
        assert!(matches!(
            repo.commit("nothing staged"),
            Err(GitError::NothingToCommit)
        ));
    }

    #[test]
    fn stage_and_unstage_all() {
        let (dir, repo) = repo_with_identity();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        std::fs::write(dir.path().join("b.txt"), "b").unwrap();
        repo.stage_all().unwrap();
        assert_eq!(repo.status().unwrap().staged_count(), 2);
        repo.unstage_all().unwrap();
        assert_eq!(repo.status().unwrap().staged_count(), 0);
    }
}
