//! Network operations delegated to the installed `git` executable.
//!
//! libgit2 does not use the user's git credential helper, so fetch/pull/push
//! run the real `git` binary. `GIT_TERMINAL_PROMPT=0` makes missing credentials
//! fail immediately with a readable error instead of hanging.

use std::path::Path;
use std::process::Command;

use crate::repo::{GitError, GitRepo};

/// Run `git` in `workdir` and return its stdout.
pub fn run_git(workdir: &Path, args: &[&str]) -> Result<String, GitError> {
    let output = Command::new("git")
        .current_dir(workdir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Err(GitError::CommandFailed(if stderr.is_empty() {
            format!("git {} failed: {stdout}", args.join(" "))
        } else {
            stderr
        }))
    }
}

impl GitRepo {
    /// Fetch all remotes and prune deleted references.
    pub fn fetch(&self) -> Result<String, GitError> {
        run_git(&self.workdir, &["fetch", "--all", "--prune"])
    }

    /// Pull the current branch, fast-forward only.
    ///
    /// Non-fast-forward situations return an error rather than silently
    /// creating merge commits or conflict markers.
    pub fn pull(&self) -> Result<String, GitError> {
        run_git(&self.workdir, &["pull", "--ff-only"])
    }

    /// Push the current branch to its upstream.
    pub fn push(&self) -> Result<String, GitError> {
        run_git(&self.workdir, &["push"])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_git_version() {
        let dir = tempfile::tempdir().unwrap();
        let out = run_git(dir.path(), &["--version"]).unwrap();
        assert!(out.contains("git version"), "output: {out}");
    }

    #[test]
    fn reports_command_failure() {
        let dir = tempfile::tempdir().unwrap();
        let err = run_git(dir.path(), &["push"]).unwrap_err();
        assert!(matches!(err, GitError::CommandFailed(_)));
    }
}
