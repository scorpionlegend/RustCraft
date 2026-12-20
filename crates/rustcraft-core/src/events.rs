//! Events broadcast by IDE services and consumed by the UI and activity log.
//!
//! Both the built-in agent and external MCP agents publish their activity
//! through the same event channel, so every operation is visible in one place.

use std::{
    fmt,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{edits::FileEdit, permissions::Capability};

/// Identifies who performed an action: the built-in agent or an external one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AgentId(String);

impl AgentId {
    /// The agent embedded in the IDE.
    pub fn builtin() -> Self {
        Self("rustcraft-agent".into())
    }

    /// An external agent connected through the MCP server or CLI.
    pub fn external(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AgentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The kind of action an agent performed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentActivityKind {
    FileRead,
    FileCreated,
    FileModified,
    FileDeleted,
    CommandExecuted,
    BuildResult,
    TestResult,
    PermissionRequest,
    Error,
}

impl AgentActivityKind {
    pub fn label(self) -> &'static str {
        match self {
            AgentActivityKind::FileRead => "Read",
            AgentActivityKind::FileCreated => "Created",
            AgentActivityKind::FileModified => "Modified",
            AgentActivityKind::FileDeleted => "Deleted",
            AgentActivityKind::CommandExecuted => "Command",
            AgentActivityKind::BuildResult => "Build",
            AgentActivityKind::TestResult => "Tests",
            AgentActivityKind::PermissionRequest => "Permission",
            AgentActivityKind::Error => "Error",
        }
    }
}

/// One entry in the Agent Activity panel.
#[derive(Clone, Debug)]
pub struct AgentActivity {
    pub agent: AgentId,
    pub kind: AgentActivityKind,
    /// Short, user-facing summary (e.g. "Modified src/main.rs").
    pub summary: String,
    /// Optional expanded detail (command line, compiler output, ...).
    pub detail: Option<String>,
    /// Milliseconds since the Unix epoch; keeps the type serializable.
    pub timestamp_ms: u64,
}

impl AgentActivity {
    pub fn new(agent: AgentId, kind: AgentActivityKind, summary: impl Into<String>) -> Self {
        Self {
            agent,
            kind,
            summary: summary.into(),
            detail: None,
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

/// Events published on the IDE event bus.
#[derive(Clone, Debug)]
pub enum IdeEvent {
    ProjectOpened {
        root: PathBuf,
    },
    ProjectClosed,
    /// Files changed on disk (by the agent, git checkout, external editor, ...).
    FilesChanged {
        paths: Vec<PathBuf>,
    },
    AgentActivity(AgentActivity),
    BuildStarted {
        command: String,
    },
    BuildOutput {
        line: String,
    },
    BuildFinished {
        success: bool,
        duration_ms: u64,
    },
    TestFinished {
        passed: u32,
        failed: u32,
    },
    PermissionRequested {
        request_id: u64,
        agent: AgentId,
        capability: Capability,
        summary: String,
    },
    PermissionResolved {
        request_id: u64,
        granted: bool,
    },
    /// An agent wants to modify files; the user must accept or reject it.
    FileEditProposed {
        proposal_id: u64,
        agent: AgentId,
        files: Vec<FileEdit>,
    },
}
