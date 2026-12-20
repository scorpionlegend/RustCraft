//! Git integration for RustCraft.
//!
//! Local repository operations (status, diff, stage, commit, branches,
//! checkout, history) use [`git2`]. Network operations (fetch, pull, push) run
//! the installed `git` executable so the user's credential helper and remote
//! configuration keep working; `GIT_TERMINAL_PROMPT=0` guarantees they fail
//! fast instead of hanging on a hidden password prompt.

pub mod diff;
pub mod remote;
pub mod repo;
pub mod types;

pub use repo::{GitError, GitRepo};
pub use types::{BranchInfo, CommitInfo, FileState, FileStatus, RepoStatus};
