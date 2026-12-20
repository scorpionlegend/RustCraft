//! Concrete IDE tools shared by the built-in agent and external MCP agents.
//!
//! Every tool:
//! * stays inside the project root ([`ToolContext::permissions`]),
//! * checks its capability before doing anything,
//! * publishes [`rustcraft_core::events::AgentActivity`] so the user sees
//!   what happened,
//! * proposes file changes through [`ProposalBroker`] instead of writing
//!   silently.

pub mod cargo_tool;
pub mod file_tools;
pub mod search_tool;

use rustcraft_core::tools::ToolRegistry;

/// Register every built-in IDE tool.
pub fn register_default_tools(registry: &mut ToolRegistry) {
    file_tools::register(registry);
    search_tool::register(registry);
    cargo_tool::register(registry);
}

/// Execute one tool without an interactive UI.
///
/// Edit proposals are accepted automatically: tools only propose after their
/// capability passed the permission policy, and the front-end that invoked
/// the tool is responsible for showing the call to its user first. With the
/// default policy, edits therefore still need an explicit Allow (or the
/// `--allow-edits` switch of the CLI/MCP entry points).
pub async fn call_tool(
    registry: &ToolRegistry,
    root: impl Into<std::path::PathBuf>,
    permissions: std::sync::Arc<rustcraft_core::permissions::PermissionManager>,
    name: &str,
    input: serde_json::Value,
) -> Result<rustcraft_core::tools::ToolOutput, rustcraft_core::tools::ToolError> {
    use std::sync::Arc;

    use rustcraft_core::{
        edits::ProposalBroker,
        events::IdeEvent,
        tools::{ToolContext, ToolError},
    };
    use tokio::sync::broadcast;

    let tool = registry
        .get(name)
        .ok_or_else(|| ToolError::InvalidInput(format!("unknown tool '{name}'")))?;
    let (events, mut receiver) = broadcast::channel(64);
    let proposals = Arc::new(ProposalBroker::default());
    let resolver = proposals.clone();
    let approvals = tokio::spawn(async move {
        while let Ok(event) = receiver.recv().await {
            if let IdeEvent::FileEditProposed { proposal_id, .. } = event {
                resolver.resolve(proposal_id, true);
            }
        }
    });
    let context = ToolContext::new(root, permissions, events).with_proposals(proposals);
    let result = tool.call(&context, input).await;
    approvals.abort();
    result
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rustcraft_core::{
        permissions::{Capability, PermissionLevel, PermissionManager},
        tools::ToolRegistry,
    };
    use serde_json::json;

    use crate::{call_tool, register_default_tools};

    fn registry() -> ToolRegistry {
        let mut registry = ToolRegistry::new();
        register_default_tools(&mut registry);
        registry
    }

    #[tokio::test]
    async fn call_tool_runs_without_a_ui() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let output = call_tool(
            &registry(),
            dir.path(),
            permissions,
            "read_file",
            json!({ "path": "a.rs" }),
        )
        .await
        .unwrap();
        assert!(output.content.contains("fn a()"));
    }

    #[tokio::test]
    async fn call_tool_applies_allowed_edits() {
        let dir = tempfile::tempdir().unwrap();
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let mut rules = permissions.rules();
        rules.set(Capability::EditFiles, PermissionLevel::Allow);
        permissions.set_rules(rules);
        call_tool(
            &registry(),
            dir.path(),
            permissions,
            "write_file",
            json!({ "path": "new.rs", "content": "pub fn n() {}\n" }),
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("new.rs")).unwrap(),
            "pub fn n() {}\n"
        );
    }

    #[tokio::test]
    async fn call_tool_refuses_edits_that_need_approval() {
        let dir = tempfile::tempdir().unwrap();
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let result = call_tool(
            &registry(),
            dir.path(),
            permissions,
            "write_file",
            json!({ "path": "new.rs", "content": "x" }),
        )
        .await;
        assert!(result.is_err());
        assert!(!dir.path().join("new.rs").exists());
    }

    #[tokio::test]
    async fn call_tool_rejects_unknown_tools() {
        let dir = tempfile::tempdir().unwrap();
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let result = call_tool(
            &registry(),
            dir.path(),
            permissions,
            "nope",
            json!({}),
        )
        .await;
        assert!(result.is_err());
    }
}
