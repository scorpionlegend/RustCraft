//! JSON-RPC request handling and the stdio transport.

use std::{path::PathBuf, sync::Arc};

use rustcraft_core::{
    permissions::PermissionManager,
    tools::{ToolContext, ToolError, ToolRegistry},
};
use serde_json::{Value, json};

use crate::protocol;

/// MCP server fronting the shared IDE tool registry.
pub struct McpServer {
    registry: ToolRegistry,
    root: PathBuf,
    permissions: Arc<PermissionManager>,
    /// Set when the server shares an embedding application's context.
    context: Option<ToolContext>,
}

impl McpServer {
    /// Build the server for one project.
    ///
    /// Edits raised by tools are answered automatically once the permission
    /// policy allowed them - the MCP host shows the tool call to its user
    /// before it runs.
    pub fn new(
        registry: ToolRegistry,
        root: impl Into<PathBuf>,
        permissions: Arc<PermissionManager>,
    ) -> Self {
        Self {
            registry,
            root: root.into(),
            permissions,
            context: None,
        }
    }

    /// Build the server on an existing tool context.
    ///
    /// The embedding application owns the proposal broker in that context, so
    /// edit proposals are resolved by it (the IDE shows its approval card)
    /// rather than accepted automatically.
    pub fn with_context(registry: ToolRegistry, context: ToolContext) -> Self {
        Self {
            registry,
            root: context.project_root.clone(),
            permissions: context.permissions.clone(),
            context: Some(context),
        }
    }

    /// Handle one decoded JSON-RPC message.
    ///
    /// Returns `None` for notifications (no `id`), which never get a reply.
    pub async fn handle(&self, message: Value) -> Option<Value> {
        if !message.is_object() {
            return Some(protocol::error(
                Value::Null,
                protocol::INVALID_REQUEST,
                "expected a JSON-RPC object",
            ));
        }
        let id = message.get("id").cloned()?;
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let params = message.get("params").cloned().unwrap_or(Value::Null);

        let result = match method {
            "initialize" => Ok(protocol::initialize_result(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(self.tools_list()),
            "tools/call" => self.tools_call(params).await,
            _ => Err((
                protocol::METHOD_NOT_FOUND,
                format!("unknown method '{method}'"),
            )),
        };
        Some(match result {
            Ok(result) => protocol::success(id, result),
            Err((code, message)) => protocol::error(id, code, message),
        })
    }

    fn tools_list(&self) -> Value {
        json!({
            "tools": self
                .registry
                .list()
                .into_iter()
                .map(|tool| json!({
                    "name": tool.name(),
                    "description": tool.description(),
                    "inputSchema": tool.input_schema(),
                }))
                .collect::<Vec<_>>(),
        })
    }

    async fn tools_call(&self, params: Value) -> Result<Value, (i64, String)> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or((protocol::INVALID_PARAMS, "'name' is required".into()))?;
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let outcome = match &self.context {
            // Embedded in an application: it owns the proposal broker and
            // resolves edit approvals itself.
            Some(context) => match self.registry.get(name) {
                Some(tool) => tool.call(context, arguments).await,
                None => Err(ToolError::InvalidInput(format!("unknown tool '{name}'"))),
            },
            None => {
                rustcraft_tools::call_tool(
                    &self.registry,
                    &self.root,
                    self.permissions.clone(),
                    name,
                    arguments,
                )
                .await
            }
        };
        Ok(match outcome {
            Ok(output) => tool_result(output.content, false),
            Err(err) => tool_result(err.to_string(), true),
        })
    }

    /// Serve newline-delimited JSON-RPC on stdin/stdout until EOF.
    pub async fn serve_stdio(&self) -> std::io::Result<()> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        let mut stdout = tokio::io::stdout();
        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            let response = match serde_json::from_str::<Value>(&line) {
                Ok(message) => self.handle(message).await,
                Err(err) => Some(protocol::error(
                    Value::Null,
                    protocol::PARSE_ERROR,
                    err.to_string(),
                )),
            };
            if let Some(response) = response {
                stdout.write_all(response.to_string().as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
            }
        }
        Ok(())
    }
}

/// MCP tool result: text content plus an error flag.
fn tool_result(text: impl Into<String>, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text.into() }],
        "isError": is_error,
    })
}

#[cfg(test)]
mod tests {
    use rustcraft_core::{
        permissions::{Capability, PermissionLevel},
        tools::ToolRegistry as Registry,
    };
    use rustcraft_tools::register_default_tools;

    use super::*;

    fn server(dir: &std::path::Path, allow_edits: bool) -> McpServer {
        let permissions = Arc::new(PermissionManager::new(dir));
        if allow_edits {
            let mut rules = permissions.rules();
            rules.set(Capability::EditFiles, PermissionLevel::Allow);
            rules.set(Capability::DeleteFiles, PermissionLevel::Allow);
            permissions.set_rules(rules);
        }
        let mut registry = Registry::new();
        register_default_tools(&mut registry);
        McpServer::new(registry, dir, permissions)
    }

    fn request(id: i64, method: &str, params: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    }

    #[tokio::test]
    async fn initialize_and_ping() {
        let dir = tempfile::tempdir().unwrap();
        let server = server(dir.path(), false);
        let response = server
            .handle(request(
                1,
                "initialize",
                json!({ "protocolVersion": "2025-06-18" }),
            ))
            .await
            .unwrap();
        assert_eq!(response["result"]["protocolVersion"], "2025-06-18");

        let pong = server.handle(request(2, "ping", json!({}))).await.unwrap();
        assert_eq!(pong["result"], json!({}));
    }

    #[tokio::test]
    async fn lists_registry_tools() {
        let dir = tempfile::tempdir().unwrap();
        let server = server(dir.path(), false);
        let response = server
            .handle(request(1, "tools/list", Value::Null))
            .await
            .unwrap();
        let tools = response["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["name"] == "read_file"));
        assert!(tools.iter().all(|tool| tool["inputSchema"].is_object()));
    }

    #[tokio::test]
    async fn calls_read_file_inside_the_project() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
        let server = server(dir.path(), false);
        let response = server
            .handle(request(
                1,
                "tools/call",
                json!({ "name": "read_file", "arguments": { "path": "a.rs" } }),
            ))
            .await
            .unwrap();
        assert_eq!(response["result"]["isError"], false);
        assert!(
            response["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("fn a()")
        );
    }

    #[tokio::test]
    async fn tool_errors_are_reported_as_content() {
        let dir = tempfile::tempdir().unwrap();
        let server = server(dir.path(), false);
        // Escaping the project sandbox is refused by the tool itself.
        let response = server
            .handle(request(
                1,
                "tools/call",
                json!({ "name": "read_file", "arguments": { "path": "../escape.rs" } }),
            ))
            .await
            .unwrap();
        assert_eq!(response["result"]["isError"], true);

        let unknown = server
            .handle(request(
                2,
                "tools/call",
                json!({ "name": "nope", "arguments": {} }),
            ))
            .await
            .unwrap();
        assert_eq!(unknown["result"]["isError"], true);
    }

    #[tokio::test]
    async fn allowed_edits_are_applied_through_the_proposal_broker() {
        let dir = tempfile::tempdir().unwrap();
        let server = server(dir.path(), true);
        let response = server
            .handle(request(
                1,
                "tools/call",
                json!({
                    "name": "write_file",
                    "arguments": { "path": "new.rs", "content": "pub fn n() {}\n" },
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response["result"]["isError"], false, "{response}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("new.rs")).unwrap(),
            "pub fn n() {}\n"
        );
    }

    #[tokio::test]
    async fn edits_need_permission() {
        let dir = tempfile::tempdir().unwrap();
        let server = server(dir.path(), false);
        let response = server
            .handle(request(
                1,
                "tools/call",
                json!({
                    "name": "write_file",
                    "arguments": { "path": "new.rs", "content": "x" },
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response["result"]["isError"], true);
        assert!(!dir.path().join("new.rs").exists());
    }

    #[tokio::test]
    async fn embedded_context_routes_proposals_to_the_owner() {
        use rustcraft_core::{edits::ProposalBroker, events::IdeEvent, tools::ToolContext};
        use tokio::sync::broadcast;

        let dir = tempfile::tempdir().unwrap();
        let permissions = Arc::new(PermissionManager::new(dir.path()));
        let mut rules = permissions.rules();
        rules.set(Capability::EditFiles, PermissionLevel::Allow);
        permissions.set_rules(rules);

        let (events, mut receiver) = broadcast::channel(16);
        let proposals = Arc::new(ProposalBroker::default());
        let context =
            ToolContext::new(dir.path(), permissions, events).with_proposals(proposals.clone());

        // The embedding application (the IDE) resolves edit proposals.
        let resolver = proposals.clone();
        tokio::spawn(async move {
            while let Ok(event) = receiver.recv().await {
                if let IdeEvent::FileEditProposed { proposal_id, .. } = event {
                    resolver.resolve(proposal_id, true);
                    break;
                }
            }
        });

        let mut registry = Registry::new();
        register_default_tools(&mut registry);
        let server = McpServer::with_context(registry, context);
        let response = server
            .handle(request(
                1,
                "tools/call",
                json!({
                    "name": "write_file",
                    "arguments": { "path": "embedded.rs", "content": "x" },
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response["result"]["isError"], false, "{response}");
        assert!(dir.path().join("embedded.rs").exists());
    }

    #[tokio::test]
    async fn notifications_get_no_response() {
        let dir = tempfile::tempdir().unwrap();
        let server = server(dir.path(), false);
        let response = server
            .handle(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        assert!(response.is_none());
    }

    #[tokio::test]
    async fn unknown_methods_and_bad_params_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let server = server(dir.path(), false);

        let response = server.handle(request(1, "nope", Value::Null)).await.unwrap();
        assert_eq!(response["error"]["code"], protocol::METHOD_NOT_FOUND);

        let response = server
            .handle(request(2, "tools/call", json!({ "arguments": {} })))
            .await
            .unwrap();
        assert_eq!(response["error"]["code"], protocol::INVALID_PARAMS);
    }
}
