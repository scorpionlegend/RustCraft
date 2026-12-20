//! Literal text search across project files.

use rustcraft_core::{
    events::{AgentActivity, AgentActivityKind, AgentId, IdeEvent},
    permissions::Capability,
    tools::{BoxFuture, IdeTool, ToolContext, ToolError, ToolOutput, ToolRegistry},
};
use serde_json::{Value, json};

use crate::file_tools::required_str;

/// Hard cap on returned matches.
pub const MAX_RESULTS: usize = 200;
/// Files larger than this are skipped.
pub const MAX_FILE_BYTES: u64 = 512 * 1024;

pub struct SearchText;

impl IdeTool for SearchText {
    fn name(&self) -> &str {
        "search_text"
    }

    fn description(&self) -> &str {
        "Search project files for a literal string (case-insensitive) and return 'file:line: text' matches. Input: {\"query\": string, \"max_results\"?: number}."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string" },
                "max_results": { "type": "number", "description": "1-200, default 50" }
            },
            "required": ["query"]
        })
    }

    fn capability(&self) -> Option<Capability> {
        Some(Capability::SearchProject)
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolContext,
        input: Value,
    ) -> BoxFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            ctx.permissions.ensure(Capability::SearchProject)?;
            let query = required_str(&input, "query")?.trim().to_string();
            if query.is_empty() {
                return Err(ToolError::InvalidInput("query must not be empty".into()));
            }
            let max_results = input
                .get("max_results")
                .and_then(Value::as_u64)
                .map(|value| value as usize)
                .unwrap_or(50)
                .clamp(1, MAX_RESULTS);
            let needle = query.to_lowercase();

            let mut results: Vec<String> = Vec::new();
            'outer: for entry in rustcraft_project::scan_file_tree(&ctx.project_root, 5000) {
                if entry.is_dir {
                    continue;
                }
                let path = rustcraft_project::file_tree::resolve_relative(
                    &ctx.project_root,
                    &entry.relative_path,
                );
                if std::fs::metadata(&path)
                    .map(|meta| meta.len() > MAX_FILE_BYTES)
                    .unwrap_or(true)
                {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                for (line_number, line) in text.lines().enumerate() {
                    if line.to_lowercase().contains(&needle) {
                        results.push(format!(
                            "{}:{}: {}",
                            entry.relative_path,
                            line_number + 1,
                            line.trim()
                        ));
                        if results.len() >= max_results {
                            break 'outer;
                        }
                    }
                }
            }

            ctx.emit(IdeEvent::AgentActivity(AgentActivity::new(
                AgentId::builtin(),
                AgentActivityKind::FileRead,
                format!("Searched for '{query}' ({} match(es))", results.len()),
            )));

            if results.is_empty() {
                Ok(ToolOutput::text("no matches"))
            } else {
                Ok(ToolOutput::text(results.join("\n")))
            }
        })
    }
}

/// Register the search tool.
pub fn register(registry: &mut ToolRegistry) {
    use std::sync::Arc;
    registry.register(Arc::new(SearchText));
}
