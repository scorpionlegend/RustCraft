//! File inspection and editing tools.
//!
//! Edits are never written directly: they become [`FileEdit`] proposals that
//! the user accepts or rejects (the IDE shows the diff).

use std::path::PathBuf;

use rustcraft_core::{
    edits::{FileEdit, FileEditAction},
    events::{AgentActivity, AgentActivityKind, AgentId, IdeEvent},
    permissions::Capability,
    tools::{BoxFuture, IdeTool, ToolContext, ToolError, ToolOutput, ToolRegistry},
};
use serde_json::{Value, json};

/// Maximum bytes returned by `read_file`.
pub const MAX_READ_BYTES: usize = 256 * 1024;
/// Maximum entries returned by `list_files`.
pub const MAX_LIST_ENTRIES: usize = 2000;

/// Resolve a user-supplied path inside the project sandbox.
pub(crate) fn scoped_path(ctx: &ToolContext, raw: &str) -> Result<PathBuf, ToolError> {
    ctx.permissions
        .resolve_in_project(raw)
        .map_err(ToolError::from)
}

pub(crate) fn required_str<'a>(input: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    input
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::InvalidInput(format!("'{key}' (string) is required")))
}

fn emit(ctx: &ToolContext, kind: AgentActivityKind, summary: impl Into<String>) {
    ctx.emit(IdeEvent::AgentActivity(AgentActivity::new(
        AgentId::builtin(),
        kind,
        summary,
    )));
}

/// Propose one or more edits and apply them only after approval.
pub(crate) async fn propose_edits(
    ctx: &ToolContext,
    edits: Vec<FileEdit>,
) -> Result<ToolOutput, ToolError> {
    let Some(proposals) = &ctx.proposals else {
        return Err(ToolError::Failed(
            "no proposal channel is connected: edits are unavailable".into(),
        ));
    };
    if edits.is_empty() {
        return Err(ToolError::InvalidInput("no edits supplied".into()));
    }

    let accepted = proposals
        .propose(AgentId::builtin(), edits.clone(), &ctx.events)
        .await;
    if !accepted {
        return Err(ToolError::Denied(
            "the proposed changes were rejected by the user".into(),
        ));
    }

    let mut applied = Vec::new();
    for edit in &edits {
        edit.apply().map_err(|err| {
            ToolError::Failed(format!("cannot write {}: {err}", edit.path.display()))
        })?;
        applied.push(edit.path.display().to_string());
        let kind = match edit.action {
            FileEditAction::Create => AgentActivityKind::FileCreated,
            FileEditAction::Update => AgentActivityKind::FileModified,
            FileEditAction::Delete => AgentActivityKind::FileDeleted,
        };
        emit(
            ctx,
            kind,
            format!("{} {}", kind.label(), edit.path.display()),
        );
    }
    Ok(ToolOutput::text(format!(
        "applied changes to: {}",
        applied.join(", ")
    )))
}

// ---- read_file -----------------------------------------------------------

pub struct ReadFile;

impl IdeTool for ReadFile {
    fn name(&self) -> &str {
        "read_file"
    }

    fn description(&self) -> &str {
        "Read a UTF-8 text file inside the project. Input: {\"path\": string}."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "path": { "type": "string", "description": "Project-relative or absolute path inside the project" } },
            "required": ["path"]
        })
    }

    fn capability(&self) -> Option<Capability> {
        Some(Capability::ReadFiles)
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolContext,
        input: Value,
    ) -> BoxFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            ctx.permissions.ensure(Capability::ReadFiles)?;
            let raw = required_str(&input, "path")?;
            let path = scoped_path(ctx, raw)?;
            let text = std::fs::read_to_string(&path).map_err(|err| {
                ToolError::Failed(format!("cannot read {}: {err}", path.display()))
            })?;
            if text.len() > MAX_READ_BYTES {
                return Err(ToolError::Failed(format!(
                    "file is larger than {MAX_READ_BYTES} bytes"
                )));
            }
            emit(ctx, AgentActivityKind::FileRead, format!("Read {raw}"));
            Ok(ToolOutput::text(text))
        })
    }
}

// ---- list_files ----------------------------------------------------------

pub struct ListFiles;

impl IdeTool for ListFiles {
    fn name(&self) -> &str {
        "list_files"
    }

    fn description(&self) -> &str {
        "List project files (build output and VCS directories are skipped). Input: {} or {\"path\": string}."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "path": { "type": "string", "description": "Optional subdirectory" } }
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
            let root = match input.get("path").and_then(Value::as_str) {
                Some(raw) => scoped_path(ctx, raw)?,
                None => ctx.project_root.clone(),
            };
            let entries = rustcraft_project::scan_file_tree(&root, MAX_LIST_ENTRIES);
            let mut text = String::new();
            for entry in entries {
                text.push_str(&"  ".repeat(entry.depth));
                text.push_str(&entry.name);
                if entry.is_dir {
                    text.push('/');
                }
                text.push('\n');
            }
            emit(ctx, AgentActivityKind::FileRead, "Listed project files");
            Ok(ToolOutput::text(text))
        })
    }
}

// ---- write_file ----------------------------------------------------------

pub struct WriteFile;

impl IdeTool for WriteFile {
    fn name(&self) -> &str {
        "write_file"
    }

    fn description(&self) -> &str {
        "Create or replace a file. The change is shown as a diff and needs user approval. Input: {\"path\": string, \"content\": string}."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string" },
                "content": { "type": "string", "description": "Full new file content" }
            },
            "required": ["path", "content"]
        })
    }

    fn capability(&self) -> Option<Capability> {
        Some(Capability::EditFiles)
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolContext,
        input: Value,
    ) -> BoxFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            ctx.permissions.ensure(Capability::EditFiles)?;
            let raw = required_str(&input, "path")?;
            let content = required_str(&input, "content")?;
            let path = scoped_path(ctx, raw)?;
            let edit = match std::fs::read_to_string(&path) {
                Ok(original) => FileEdit::update(path.clone(), original, content),
                Err(_) => FileEdit::create(path.clone(), content),
            };
            propose_edits(ctx, vec![edit]).await
        })
    }
}

// ---- apply_edits (multi-file) ---------------------------------------------

pub struct ApplyEdits;

impl IdeTool for ApplyEdits {
    fn name(&self) -> &str {
        "apply_edits"
    }

    fn description(&self) -> &str {
        "Edit one or more files in a single approval. Each edit: {\"path\": string, \"old_text\": string?, \"new_text\": string}. Existing files require old_text, which must occur exactly once. Input: {\"edits\": [edit, ...]}."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "edits": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string" },
                            "old_text": { "type": "string", "description": "Text to replace; omit to create a new file" },
                            "new_text": { "type": "string" }
                        },
                        "required": ["path", "new_text"]
                    }
                }
            },
            "required": ["edits"]
        })
    }

    fn capability(&self) -> Option<Capability> {
        Some(Capability::EditFiles)
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolContext,
        input: Value,
    ) -> BoxFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            ctx.permissions.ensure(Capability::EditFiles)?;
            let edits = input
                .get("edits")
                .and_then(Value::as_array)
                .ok_or_else(|| ToolError::InvalidInput("'edits' (array) is required".into()))?;
            if edits.is_empty() {
                return Err(ToolError::InvalidInput("no edits supplied".into()));
            }

            let mut proposals = Vec::with_capacity(edits.len());
            for edit in edits {
                let raw = required_str(edit, "path")?;
                let new_text = required_str(edit, "new_text")?;
                let old_text = edit.get("old_text").and_then(Value::as_str);
                let path = scoped_path(ctx, raw)?;

                let proposal = match (std::fs::read_to_string(&path), old_text) {
                    (Ok(original), Some(old)) => {
                        if old.is_empty() {
                            return Err(ToolError::InvalidInput(
                                "old_text must not be empty".into(),
                            ));
                        }
                        let occurrences = original.matches(old).count();
                        if occurrences != 1 {
                            return Err(ToolError::Failed(format!(
                                "old_text occurs {occurrences} time(s) in {}; it must occur exactly once",
                                path.display()
                            )));
                        }
                        FileEdit::update(
                            path.clone(),
                            original.clone(),
                            original.replacen(old, new_text, 1),
                        )
                    }
                    (Ok(_), None) => {
                        return Err(ToolError::InvalidInput(format!(
                            "{} exists: old_text is required to modify it",
                            path.display()
                        )));
                    }
                    (Err(_), Some(_)) => {
                        return Err(ToolError::Failed(format!(
                            "{} does not exist; omit old_text to create it",
                            path.display()
                        )));
                    }
                    (Err(_), None) => FileEdit::create(path.clone(), new_text),
                };
                proposals.push(proposal);
            }
            propose_edits(ctx, proposals).await
        })
    }
}

// ---- delete_file ---------------------------------------------------------

pub struct DeleteFile;

impl IdeTool for DeleteFile {
    fn name(&self) -> &str {
        "delete_file"
    }

    fn description(&self) -> &str {
        "Delete a file (requires approval). Input: {\"path\": string}."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        })
    }

    fn capability(&self) -> Option<Capability> {
        Some(Capability::DeleteFiles)
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolContext,
        input: Value,
    ) -> BoxFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            ctx.permissions.ensure(Capability::DeleteFiles)?;
            let raw = required_str(&input, "path")?;
            let path = scoped_path(ctx, raw)?;
            let original = std::fs::read_to_string(&path).map_err(|err| {
                ToolError::Failed(format!("cannot read {}: {err}", path.display()))
            })?;
            propose_edits(ctx, vec![FileEdit::delete(path.clone(), original)]).await
        })
    }
}

/// Register the file tools.
pub fn register(registry: &mut ToolRegistry) {
    use std::sync::Arc;
    registry.register(Arc::new(ReadFile));
    registry.register(Arc::new(ListFiles));
    registry.register(Arc::new(WriteFile));
    registry.register(Arc::new(ApplyEdits));
    registry.register(Arc::new(DeleteFile));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use rustcraft_core::{
        edits::ProposalBroker,
        events::IdeEvent,
        permissions::{PermissionLevel, PermissionManager},
    };
    use tokio::sync::broadcast;

    fn context(
        dir: &std::path::Path,
        proposals: Option<Arc<ProposalBroker>>,
    ) -> (ToolContext, broadcast::Receiver<IdeEvent>) {
        let (events, rx) = broadcast::channel(32);
        let permissions = Arc::new(PermissionManager::new(dir));
        // These tests exercise the edit-proposal flow, so edits are allowed
        // up front; the proposal broker remains the approval gate.
        let mut rules = permissions.rules();
        rules.set(Capability::EditFiles, PermissionLevel::Allow);
        permissions.set_rules(rules);
        let mut ctx = ToolContext::new(dir, permissions, events);
        if let Some(proposals) = proposals {
            ctx = ctx.with_proposals(proposals);
        }
        (ctx, rx)
    }

    #[tokio::test]
    async fn reads_lists_and_searches() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn alpha() {}\n").unwrap();
        std::fs::write(dir.path().join("b.rs"), "fn beta() { alpha(); }\n").unwrap();
        let (ctx, _rx) = context(dir.path(), None);

        let read = ReadFile
            .call(&ctx, json!({ "path": "a.rs" }))
            .await
            .unwrap();
        assert!(read.content.contains("alpha"));

        let listing = ListFiles.call(&ctx, json!({})).await.unwrap();
        assert!(listing.content.contains("a.rs"));
        assert!(listing.content.contains("b.rs"));

        let search = crate::search_tool::SearchText
            .call(&ctx, json!({ "query": "alpha" }))
            .await
            .unwrap();
        assert!(
            search.content.contains("a.rs:1"),
            "search: {}",
            search.content
        );
        assert!(
            search.content.contains("b.rs:1"),
            "search: {}",
            search.content
        );
    }

    #[tokio::test]
    async fn rejects_paths_outside_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let (ctx, _rx) = context(dir.path(), None);
        let result = ReadFile.call(&ctx, json!({ "path": "../escape.rs" })).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn edit_applies_only_after_approval() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "old\n").unwrap();
        let broker = Arc::new(ProposalBroker::default());
        let (ctx, mut events) = context(dir.path(), Some(broker.clone()));

        let path = dir.path().to_path_buf();
        let resolver = broker.clone();
        tokio::spawn(async move {
            while let Ok(event) = events.recv().await {
                if let IdeEvent::FileEditProposed {
                    proposal_id, files, ..
                } = event
                {
                    assert_eq!(files[0].updated, "new\n");
                    // Nothing is written before the decision.
                    assert_eq!(std::fs::read_to_string(path.join("a.rs")).unwrap(), "old\n");
                    resolver.resolve(proposal_id, true);
                    break;
                }
            }
        });

        let result = ApplyEdits
            .call(
                &ctx,
                json!({ "edits": [{ "path": "a.rs", "old_text": "old", "new_text": "new" }] }),
            )
            .await
            .unwrap();
        assert!(result.content.contains("a.rs"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
            "new\n"
        );
    }

    #[tokio::test]
    async fn rejected_edit_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let broker = Arc::new(ProposalBroker::default());
        let (ctx, mut events) = context(dir.path(), Some(broker.clone()));

        let resolver = broker.clone();
        tokio::spawn(async move {
            if let Ok(IdeEvent::FileEditProposed { proposal_id, .. }) = events.recv().await {
                resolver.resolve(proposal_id, false);
            }
        });

        let result = WriteFile
            .call(&ctx, json!({ "path": "new.rs", "content": "x" }))
            .await;
        assert!(matches!(result, Err(ToolError::Denied(_))));
        assert!(!dir.path().join("new.rs").exists());
    }

    #[tokio::test]
    async fn edit_without_proposal_channel_fails() {
        let dir = tempfile::tempdir().unwrap();
        let (ctx, _rx) = context(dir.path(), None);
        let result = WriteFile
            .call(&ctx, json!({ "path": "new.rs", "content": "x" }))
            .await;
        assert!(result.is_err());
        assert!(!dir.path().join("new.rs").exists());
    }

    #[tokio::test]
    async fn old_text_must_be_unique() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "dup dup").unwrap();
        let broker = Arc::new(ProposalBroker::default());
        let (ctx, _rx) = context(dir.path(), Some(broker));
        let result = ApplyEdits
            .call(
                &ctx,
                json!({ "edits": [{ "path": "a.rs", "old_text": "dup", "new_text": "x" }] }),
            )
            .await;
        assert!(matches!(result, Err(ToolError::Failed(_))));
    }
}
