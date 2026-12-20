//! Plain data types describing repository state.

/// State of one path in the working tree or index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    Added,
    Modified,
    Deleted,
    Renamed,
    TypeChanged,
    Untracked,
    Conflicted,
}

impl FileState {
    /// Short code shown in the Git panel, similar to `git status`.
    pub fn short(self) -> &'static str {
        match self {
            FileState::Added => "A",
            FileState::Modified => "M",
            FileState::Deleted => "D",
            FileState::Renamed => "R",
            FileState::TypeChanged => "T",
            FileState::Untracked => "?",
            FileState::Conflicted => "!",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FileState::Added => "Added",
            FileState::Modified => "Modified",
            FileState::Deleted => "Deleted",
            FileState::Renamed => "Renamed",
            FileState::TypeChanged => "Type changed",
            FileState::Untracked => "Untracked",
            FileState::Conflicted => "Conflicted",
        }
    }
}

/// One changed file. A file can appear twice (staged and unstaged changes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStatus {
    /// Path relative to the repository root, `/` separated.
    pub path: String,
    pub state: FileState,
    /// True when the change is in the index (ready to commit).
    pub staged: bool,
}

/// Snapshot of the repository state for the UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoStatus {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub files: Vec<FileStatus>,
}

impl RepoStatus {
    pub fn is_clean(&self) -> bool {
        self.files.is_empty()
    }

    /// Number of staged changes.
    pub fn staged_count(&self) -> usize {
        self.files.iter().filter(|file| file.staged).count()
    }
}

/// One commit in the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitInfo {
    /// Full hexadecimal object id.
    pub id: String,
    pub summary: String,
    pub author: String,
    /// Author time in milliseconds since the Unix epoch.
    pub time_ms: i64,
}

/// One branch reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    pub is_head: bool,
    pub is_remote: bool,
}
