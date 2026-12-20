//! The centralized IDE tool interface.
//!
//! Every capability exposed to an agent - built-in or external - is a
//! [`IdeTool`] registered in a [`ToolRegistry`]. This guarantees that file
//! operations, Cargo execution and inspection behave identically no matter
//! which agent drives them.

use std::{
    collections::BTreeMap,
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
};

use serde_json::Value;
use tokio::sync::broadcast;

use crate::{
    events::IdeEvent,
    permissions::{Capability, PermissionManager},
};

/// Boxed future used by the object-safe tool trait.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Execution context handed to every tool invocation.
#[derive(Clone)]
pub struct ToolContext {
    pub project_root: PathBuf,
    pub permissions: Arc<PermissionManager>,
    pub events: broadcast::Sender<IdeEvent>,
    /// Routes file-edit proposals to the user for approval.
    pub proposals: Option<Arc<crate::edits::ProposalBroker>>,
}

impl ToolContext {
    pub fn new(
        project_root: impl Into<PathBuf>,
        permissions: Arc<PermissionManager>,
        events: broadcast::Sender<IdeEvent>,
    ) -> Self {
        Self {
            project_root: project_root.into(),
            permissions,
            events,
            proposals: None,
        }
    }

    /// Attach the proposal broker used by editing tools.
    pub fn with_proposals(mut self, proposals: Arc<crate::edits::ProposalBroker>) -> Self {
        self.proposals = Some(proposals);
        self
    }

    /// Publish an event, ignoring "no receivers" errors.
    pub fn emit(&self, event: IdeEvent) {
        let _ = self.events.send(event);
    }
}

/// Successful tool result returned to an agent.
#[derive(Clone, Debug)]
pub struct ToolOutput {
    /// Text shown to the model / external agent.
    pub content: String,
    /// Structured payload for programmatic consumers.
    pub structured: Option<Value>,
}

impl ToolOutput {
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            structured: None,
        }
    }

    pub fn with_structured(mut self, value: Value) -> Self {
        self.structured = Some(value);
        self
    }
}

/// Errors returned by tools.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("invalid tool input: {0}")]
    InvalidInput(String),
    #[error("permission denied: {0}")]
    Denied(String),
    #[error("approval required for {capability}")]
    ApprovalRequired { capability: Capability },
    #[error("tool failed: {0}")]
    Failed(String),
}

impl From<crate::error::CoreError> for ToolError {
    fn from(err: crate::error::CoreError) -> Self {
        match err {
            crate::error::CoreError::PermissionDenied { capability } => {
                ToolError::Denied(format!("{capability} is denied"))
            }
            crate::error::CoreError::ApprovalRequired { capability } => {
                ToolError::ApprovalRequired { capability }
            }
            other => ToolError::Failed(other.to_string()),
        }
    }
}

/// A capability exposed to agents.
///
/// Implementations must validate input, respect [`ToolContext::permissions`]
/// and stay inside the project root. They should emit activity events so the
/// user can see what happened.
pub trait IdeTool: Send + Sync {
    /// Unique tool name, e.g. `read_file` (MCP-compatible naming).
    fn name(&self) -> &str;
    /// Description shown to the model.
    fn description(&self) -> &str;
    /// JSON schema of the accepted input.
    fn input_schema(&self) -> Value;
    /// Primary capability this tool exercises (drives agent mode policies).
    /// `None` means "unknown", which agents may only call in permissive modes.
    fn capability(&self) -> Option<Capability> {
        None
    }
    /// Execute the tool.
    fn call<'a>(
        &'a self,
        ctx: &'a ToolContext,
        input: Value,
    ) -> BoxFuture<'a, Result<ToolOutput, ToolError>>;
}

/// A collection of tools addressable by name.
#[derive(Clone, Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn IdeTool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a tool; a later registration replaces an earlier one.
    pub fn register(&mut self, tool: Arc<dyn IdeTool>) {
        self.tools.insert(tool.name().to_string(), tool);
    }

    /// Find a tool by name.
    pub fn get(&self, name: &str) -> Option<Arc<dyn IdeTool>> {
        self.tools.get(name).cloned()
    }

    /// All registered tools, sorted by name.
    pub fn list(&self) -> Vec<Arc<dyn IdeTool>> {
        self.tools.values().cloned().collect()
    }

    /// Number of registered tools.
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }
}
