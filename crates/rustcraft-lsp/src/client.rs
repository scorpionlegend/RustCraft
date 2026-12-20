//! Language server client: JSON-RPC request/response, document sync and
//! diagnostics.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicU8, Ordering},
    },
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite, BufReader, BufWriter},
    process::{Child, Command},
    sync::{broadcast, mpsc, oneshot},
    task::JoinHandle,
};

use crate::{
    transport,
    types::{CompletionItem, Diagnostic, Location, Position},
};

/// Errors from the LSP client.
#[derive(Debug, thiserror::Error)]
pub enum LspError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("failed to start language server '{binary}': {source}")]
    Spawn {
        binary: String,
        source: std::io::Error,
    },
    #[error("language server disconnected")]
    Disconnected,
    #[error("language server error: {0}")]
    ServerError(String),
    #[error("invalid path for a file URI: {}", .0.display())]
    InvalidPath(PathBuf),
    #[error("no open document at {}", .0.display())]
    DocumentNotOpen(PathBuf),
}

/// Diagnostics published by the server for one document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedDiagnostics {
    pub uri: String,
    pub diagnostics: Vec<Diagnostic>,
}

/// Result of the initialize handshake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitializeResult {
    pub server_name: String,
    /// 1 = full sync, 2 = incremental.
    pub sync_kind: u8,
}

struct DocumentState {
    uri: String,
    version: i64,
    text: String,
}

struct Shared {
    outgoing: mpsc::UnboundedSender<Value>,
    pending: Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>,
    next_id: AtomicI64,
    diagnostics: broadcast::Sender<PublishedDiagnostics>,
    documents: Mutex<HashMap<PathBuf, DocumentState>>,
    sync_kind: AtomicU8,
    child: Mutex<Option<Child>>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            if let Some(mut child) = child.take() {
                let _ = child.start_kill();
            }
        }
    }
}

/// Handle to a running language server. Cheap to clone and share.
#[derive(Clone)]
pub struct LspClient {
    shared: Arc<Shared>,
    #[allow(dead_code)] // keeps the reader task alive for the client's lifetime
    reader_task: Arc<JoinHandle<()>>,
}

impl LspClient {
    /// Launch a language server process (e.g. `rust-analyzer`) in `root`.
    pub async fn start(binary: &str, args: &[String], root: &Path) -> Result<Self, LspError> {
        let mut command = Command::new(binary);
        command
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|source| LspError::Spawn {
            binary: binary.to_string(),
            source,
        })?;
        let stdin = child.stdin.take().ok_or_else(|| {
            LspError::Io(std::io::Error::other("language server stdin unavailable"))
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            LspError::Io(std::io::Error::other("language server stdout unavailable"))
        })?;
        Ok(Self::from_io(stdout, stdin, Some(child)))
    }

    /// Connect over arbitrary streams (tests, alternative transports).
    pub async fn connect<R, W>(reader: R, writer: W) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::from_io(reader, writer, None)
    }

    fn from_io<R, W>(reader: R, writer: W, child: Option<Child>) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (outgoing, mut outgoing_rx) = mpsc::unbounded_channel::<Value>();
        tokio::spawn(async move {
            let mut writer = BufWriter::new(writer);
            while let Some(message) = outgoing_rx.recv().await {
                if transport::write_message(&mut writer, &message)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });

        let (diagnostics, _) = broadcast::channel(64);
        let shared = Arc::new(Shared {
            outgoing,
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            diagnostics,
            documents: Mutex::new(HashMap::new()),
            sync_kind: AtomicU8::new(2),
            child: Mutex::new(child),
        });

        let reader_shared = shared.clone();
        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(reader);
            loop {
                match transport::read_message(&mut reader).await {
                    Ok(Some(message)) => handle_incoming(&reader_shared, message),
                    Ok(None) | Err(_) => break,
                }
            }
            // Fail all outstanding requests when the server goes away.
            if let Ok(mut pending) = reader_shared.pending.lock() {
                pending.clear();
            }
        });

        Self {
            shared,
            reader_task: Arc::new(reader_task),
        }
    }

    /// Run the `initialize` handshake and return server information.
    pub async fn initialize(&self, root: &Path) -> Result<InitializeResult, LspError> {
        let root_uri =
            crate::types::path_to_uri(root).map_err(|_| LspError::InvalidPath(root.to_path_buf()))?;
        let workspace_name = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "workspace".into());
        let params = json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "RustCraft", "version": env!("CARGO_PKG_VERSION") },
            "rootUri": root_uri,
            "workspaceFolders": [{ "uri": root_uri, "name": workspace_name }],
            "capabilities": {
                "textDocument": {
                    "synchronization": { "didSave": true },
                    "completion": { "completionItem": { "snippetSupport": false } },
                    "definition": {},
                    "references": {},
                    "diagnostic": { "dynamicRegistration": false },
                    "publishDiagnostics": {}
                },
                "workspace": { "workspaceFolders": true, "configuration": true }
            }
        });

        let result = self.request("initialize", params).await?;
        let server_name = result
            .get("serverInfo")
            .and_then(|info| info.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("language server")
            .to_string();
        let sync = result
            .get("capabilities")
            .and_then(|capabilities| capabilities.get("textDocumentSync"));
        let sync_kind = match sync {
            Some(Value::Number(number)) => number.as_u64().unwrap_or(2) as u8,
            Some(Value::Object(object)) => {
                object.get("change").and_then(Value::as_u64).unwrap_or(2) as u8
            }
            _ => 2,
        };
        self.shared.sync_kind.store(sync_kind.max(1), Ordering::SeqCst);
        self.notify("initialized", json!({}))?;
        Ok(InitializeResult {
            server_name,
            sync_kind,
        })
    }

    /// Send a request and wait for its response.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, LspError> {
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = oneshot::channel();
        self.shared
            .pending
            .lock()
            .map_err(|_| LspError::Disconnected)?
            .insert(id, sender);
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        match receiver.await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(message)) => Err(LspError::ServerError(message)),
            Err(_) => Err(LspError::Disconnected),
        }
    }

    /// Send a notification (no response expected).
    pub fn notify(&self, method: &str, params: Value) -> Result<(), LspError> {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    fn send(&self, message: Value) -> Result<(), LspError> {
        self.shared
            .outgoing
            .send(message)
            .map_err(|_| LspError::Disconnected)
    }

    /// Subscribe to diagnostics notifications.
    pub fn diagnostics_receiver(&self) -> broadcast::Receiver<PublishedDiagnostics> {
        self.shared.diagnostics.subscribe()
    }

    /// Documentation text for the symbol at a position (`textDocument/hover`).
    ///
    /// Returns rustdoc rendered as markdown by rust-analyzer.
    pub async fn hover(
        &self,
        path: &Path,
        line: usize,
        char_column: usize,
    ) -> Result<Option<String>, LspError> {
        let uri = self.uri_for(path)?;
        let position = self.position_for(path, line, char_column)?;
        let result = self
            .request(
                "textDocument/hover",
                json!({ "textDocument": { "uri": uri }, "position": position }),
            )
            .await?;
        Ok(extract_hover_text(
            result.get("contents").unwrap_or(&Value::Null),
        ))
    }

    /// Pull diagnostics for one document (`textDocument/diagnostic`).    ///
    /// Modern servers such as rust-analyzer report diagnostics on demand
    /// instead of pushing them.
    pub async fn pull_diagnostics(&self, path: &Path) -> Result<Vec<Diagnostic>, LspError> {
        let uri = self.uri_for(path)?;
        let result = self
            .request(
                "textDocument/diagnostic",
                json!({ "textDocument": { "uri": uri } }),
            )
            .await?;
        if result.get("kind").and_then(Value::as_str) == Some("unchanged") {
            return Ok(Vec::new());
        }
        let items = result
            .get("items")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new()));
        Ok(serde_json::from_value(items).unwrap_or_default())
    }

    /// Tell the server a document was opened (or changed if already open).
    pub fn open_document(&self, path: &Path, text: &str) -> Result<(), LspError> {
        let uri = crate::types::path_to_uri(path)
            .map_err(|_| LspError::InvalidPath(path.to_path_buf()))?;
        {
            let mut documents = self.documents()?;
            if documents.contains_key(path) {
                drop(documents);
                return self.change_document(path, text);
            }
            documents.insert(
                path.to_path_buf(),
                DocumentState {
                    uri: uri.clone(),
                    version: 1,
                    text: text.to_string(),
                },
            );
        }
        self.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": "rust",
                    "version": 1,
                    "text": text
                }
            }),
        )
    }

    /// Send the new document text (incremental when the server supports it).
    pub fn change_document(&self, path: &Path, text: &str) -> Result<(), LspError> {
        let (uri, version, changes) = {
            let mut documents = self.documents()?;
            let Some(state) = documents.get_mut(path) else {
                drop(documents);
                return self.open_document(path, text);
            };
            let old = std::mem::replace(&mut state.text, text.to_string());
            state.version += 1;
            let changes = if self.shared.sync_kind.load(Ordering::SeqCst) == 2 {
                full_text_change(&old, text)
            } else {
                vec![json!({ "text": text })]
            };
            (state.uri.clone(), state.version, changes)
        };
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": changes
            }),
        )
    }

    /// Tell the server a document was saved.
    pub fn save_document(&self, path: &Path) -> Result<(), LspError> {
        let uri = self.uri_for(path)?;
        self.notify("textDocument/didSave", json!({ "textDocument": { "uri": uri } }))
    }

    /// Tell the server a document was closed.
    pub fn close_document(&self, path: &Path) -> Result<(), LspError> {
        let uri = {
            let mut documents = self.documents()?;
            match documents.remove(path) {
                Some(state) => state.uri,
                None => {
                    drop(documents);
                    crate::types::path_to_uri(path)
                        .map_err(|_| LspError::InvalidPath(path.to_path_buf()))?
                }
            }
        };
        self.notify("textDocument/didClose", json!({ "textDocument": { "uri": uri } }))
    }

    /// Completion suggestions at a position (`line` and char column).
    pub async fn completion(
        &self,
        path: &Path,
        line: usize,
        char_column: usize,
    ) -> Result<Vec<CompletionItem>, LspError> {
        let uri = self.uri_for(path)?;
        let position = self.position_for(path, line, char_column)?;
        let result = self
            .request(
                "textDocument/completion",
                json!({ "textDocument": { "uri": uri }, "position": position }),
            )
            .await?;
        let items = match result {
            Value::Array(items) => items,
            Value::Object(object) => object
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect())
    }

    /// Go to definition; returns every target location.
    pub async fn definition(
        &self,
        path: &Path,
        line: usize,
        char_column: usize,
    ) -> Result<Vec<Location>, LspError> {
        let uri = self.uri_for(path)?;
        let position = self.position_for(path, line, char_column)?;
        let result = self
            .request(
                "textDocument/definition",
                json!({ "textDocument": { "uri": uri }, "position": position }),
            )
            .await?;
        Ok(parse_locations(&result))
    }

    /// Find references; returns every location.
    pub async fn references(
        &self,
        path: &Path,
        line: usize,
        char_column: usize,
    ) -> Result<Vec<Location>, LspError> {
        let uri = self.uri_for(path)?;
        let position = self.position_for(path, line, char_column)?;
        let result = self
            .request(
                "textDocument/references",
                json!({
                    "textDocument": { "uri": uri },
                    "position": position,
                    "context": { "includeDeclaration": true }
                }),
            )
            .await?;
        Ok(parse_locations(&result))
    }

    fn documents(&self) -> Result<std::sync::MutexGuard<'_, HashMap<PathBuf, DocumentState>>, LspError> {
        self.shared.documents.lock().map_err(|_| LspError::Disconnected)
    }

    fn uri_for(&self, path: &Path) -> Result<String, LspError> {
        let documents = self.documents()?;
        if let Some(state) = documents.get(path) {
            return Ok(state.uri.clone());
        }
        drop(documents);
        crate::types::path_to_uri(path).map_err(|_| LspError::InvalidPath(path.to_path_buf()))
    }

    /// Convert a char-based column to an LSP UTF-16 position.
    fn position_for(
        &self,
        path: &Path,
        line: usize,
        char_column: usize,
    ) -> Result<Position, LspError> {
        let documents = self.documents()?;
        let text = documents
            .get(path)
            .map(|state| state.text.as_str())
            .ok_or_else(|| LspError::DocumentNotOpen(path.to_path_buf()))?;
        let line_text = text.split('\n').nth(line).unwrap_or("");
        let character: usize = line_text.chars().take(char_column).map(char::len_utf16).sum();
        Ok(Position {
            line: line as u32,
            character: character as u32,
        })
    }
}

fn handle_incoming(shared: &Arc<Shared>, message: Value) {
    if std::env::var_os("RUSTCRAFT_LSP_TRACE").is_some() {
        match message.get("method").and_then(Value::as_str) {
            Some(method) => eprintln!("lsp <- {method}"),
            None => eprintln!("lsp <- response"),
        }
    }

    if let Some(id) = message.get("id").and_then(Value::as_i64) {
        if message.get("method").is_none() {
            // Response to one of our requests.
            let sender = shared
                .pending
                .lock()
                .ok()
                .and_then(|mut pending| pending.remove(&id));
            if let Some(sender) = sender {
                let result = match message.get("error") {
                    Some(error) => Err(error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error")
                        .to_string()),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = sender.send(result);
            }
            return;
        }

        // Server -> client request: reply with a minimal valid answer.
        let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
        let result = if method == "workspace/configuration" {
            json!([])
        } else {
            Value::Null
        };
        let _ = shared
            .outgoing
            .send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        return;
    }

    if message.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics") {
        if let Some(params) = message.get("params") {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or_default();
            let diagnostics: Vec<Diagnostic> = params
                .get("diagnostics")
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            let _ = shared.diagnostics.send(PublishedDiagnostics {
                uri: uri.to_string(),
                diagnostics,
            });
        }
    }
}

/// Flatten LSP hover contents (`MarkupContent`, `MarkedString` or arrays).
fn extract_hover_text(contents: &Value) -> Option<String> {
    match contents {
        Value::String(text) => Some(text.clone()),
        Value::Object(map) => map
            .get("value")
            .and_then(Value::as_str)
            .map(str::to_string),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().filter_map(extract_hover_text).collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n\n"))
            }
        }
        _ => None,
    }
}

/// Parse `Location | Location[] | LocationLink[] | null` responses.
fn parse_locations(value: &Value) -> Vec<Location> {
    match value {
        Value::Null => Vec::new(),
        Value::Array(items) => items.iter().flat_map(parse_locations).collect(),
        Value::Object(map) => {
            if map.contains_key("uri") {
                serde_json::from_value(value.clone()).ok().into_iter().collect()
            } else if let Some(target_uri) = map.get("targetUri") {
                let range = map
                    .get("targetSelectionRange")
                    .or_else(|| map.get("targetRange"))
                    .cloned()
                    .unwrap_or(Value::Null);
                serde_json::from_value(json!({ "uri": target_uri, "range": range }))
                    .ok()
                    .into_iter()
                    .collect()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

/// One incremental change replacing the diff between `old` and `new`.
fn full_text_change(old: &str, new: &str) -> Vec<Value> {
    let old_chars: Vec<char> = old.chars().collect();
    let new_chars: Vec<char> = new.chars().collect();

    let mut prefix = 0;
    while prefix < old_chars.len().min(new_chars.len()) && old_chars[prefix] == new_chars[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < (old_chars.len() - prefix).min(new_chars.len() - prefix)
        && old_chars[old_chars.len() - 1 - suffix] == new_chars[new_chars.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let start = position_at(&old_chars, prefix);
    let end = position_at(&old_chars, old_chars.len() - suffix);
    let inserted: String = new_chars[prefix..new_chars.len() - suffix].iter().collect();
    vec![json!({
        "range": { "start": start, "end": end },
        "text": inserted
    })]
}

fn position_at(chars: &[char], char_index: usize) -> Position {
    let mut line = 0u32;
    let mut character = 0u32;
    for ch in chars.iter().take(char_index) {
        if *ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += ch.len_utf16() as u32;
        }
    }
    Position { line, character }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncRead, AsyncWrite, BufReader, duplex};

    async fn respond<W: AsyncWrite + Unpin>(writer: &mut W, id: Value, result: Value) {
        transport::write_message(
            writer,
            &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        )
        .await
        .unwrap();
    }

    async fn mock_server<R, W>(reader: R, mut writer: W)
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let mut reader = BufReader::new(reader);
        while let Ok(Some(message)) = transport::read_message(&mut reader).await {
            let method = message
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let id = message.get("id").cloned().unwrap_or(Value::Null);

            match method.as_str() {
                "initialize" => {
                    respond(
                        &mut writer,
                        id,
                        json!({
                            "capabilities": {
                                "textDocumentSync": { "change": 2 },
                                "completionProvider": {},
                                "definitionProvider": true,
                                "referencesProvider": true
                            },
                            "serverInfo": { "name": "mock-lsp" }
                        }),
                    )
                    .await;
                }
                "textDocument/didOpen" => {
                    transport::write_message(
                        &mut writer,
                        &json!({
                            "jsonrpc": "2.0",
                            "method": "textDocument/publishDiagnostics",
                            "params": {
                                "uri": message["params"]["textDocument"]["uri"],
                                "diagnostics": [{
                                    "range": { "start": { "line": 0, "character": 0 },
                                                "end": { "line": 0, "character": 2 } },
                                    "severity": 1,
                                    "message": "mock error"
                                }]
                            }
                        }),
                    )
                    .await
                    .unwrap();
                }
                "textDocument/completion" => {
                    respond(
                        &mut writer,
                        id,
                        json!([
                            { "label": "println", "detail": "macro",
                              "textEdit": { "newText": "println!()" } },
                            { "label": "print" }
                        ]),
                    )
                    .await;
                }
                "textDocument/hover" => {
                    respond(
                        &mut writer,
                        id,
                        json!({
                            "contents": {
                                "kind": "markdown",
                                "value": "```rust\npub fn greet() -> u32\n```\n\nReturns 42."
                            }
                        }),
                    )
                    .await;
                }
                "textDocument/definition" => {
                    respond(
                        &mut writer,
                        id,
                        json!({
                            "uri": "file:///mock/src/lib.rs",
                            "range": { "start": { "line": 3, "character": 1 },
                                        "end": { "line": 3, "character": 5 } }
                        }),
                    )
                    .await;
                }
                "textDocument/references" => {
                    respond(
                        &mut writer,
                        id,
                        json!([
                            { "uri": "file:///mock/src/lib.rs",
                              "range": { "start": { "line": 1, "character": 0 },
                                          "end": { "line": 1, "character": 4 } } },
                            { "uri": "file:///mock/src/lib.rs",
                              "range": { "start": { "line": 7, "character": 2 },
                                          "end": { "line": 7, "character": 6 } } }
                        ]),
                    )
                    .await;
                }
                _ => {
                    if !id.is_null() {
                        respond(&mut writer, id, Value::Null).await;
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn speaks_the_protocol() {
        let (client_read, server_write) = duplex(16384);
        let (server_read, client_write) = duplex(16384);
        tokio::spawn(mock_server(server_read, server_write));

        let client = LspClient::connect(client_read, client_write).await;
        let dir = tempfile::tempdir().unwrap();
        let init = client.initialize(dir.path()).await.unwrap();
        assert_eq!(init.server_name, "mock-lsp");
        assert_eq!(init.sync_kind, 2);

        let mut diagnostics = client.diagnostics_receiver();
        let file = dir.path().join("main.rs");
        client.open_document(&file, "fn main() {}\n").unwrap();
        let published = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            diagnostics.recv(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(published.diagnostics.len(), 1);
        assert_eq!(published.diagnostics[0].message, "mock error");

        client
            .change_document(&file, "fn main() { let x = 1; }\n")
            .unwrap();
        let completions = client.completion(&file, 0, 12).await.unwrap();
        assert_eq!(completions.len(), 2);
        assert_eq!(completions[0].insertion(), Some("println!()"));

        let definitions = client.definition(&file, 0, 3).await.unwrap();
        assert_eq!(definitions.len(), 1);
        assert_eq!(definitions[0].range.start.line, 3);

        let references = client.references(&file, 0, 3).await.unwrap();
        assert_eq!(references.len(), 2);

        let hover = client.hover(&file, 0, 9).await.unwrap().unwrap();
        assert!(hover.contains("pub fn greet"), "hover: {hover}");

        client.close_document(&file).unwrap();
    }

    #[test]
    fn incremental_change_is_minimal() {
        let changes = full_text_change("hello world", "hello brave world");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0]["text"], "brave ");
        assert_eq!(changes[0]["range"]["start"]["character"], 6);
        assert_eq!(changes[0]["range"]["end"]["character"], 6);
    }

    #[test]
    fn utf16_positions() {
        // '😀' is two UTF-16 code units.
        let position = position_at(&['a', '😀', 'b'], 2);
        assert_eq!(position, Position { line: 0, character: 3 });
        let position = position_at(&['a', '\n', 'b'], 2);
        assert_eq!(position, Position { line: 1, character: 0 });
    }

    #[test]
    fn extracts_hover_shapes() {
        assert_eq!(extract_hover_text(&json!("plain")), Some("plain".into()));
        assert_eq!(
            extract_hover_text(&json!({ "kind": "markdown", "value": "**doc**" })),
            Some("**doc**".into())
        );
        assert_eq!(
            extract_hover_text(&json!(["a", { "value": "b" }])),
            Some("a\n\nb".into())
        );
        assert_eq!(extract_hover_text(&Value::Null), None);
    }

    #[tokio::test]
    #[ignore = "requires rust-analyzer on PATH"]
    async fn live_rust_analyzer() {
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"live-demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )
        .unwrap();
        let source = "pub fn greet() -> u32 { 42 }\n\npub fn caller() -> u32 { greet() }\n";
        std::fs::write(dir.path().join("src/lib.rs"), source).unwrap();

        let client = LspClient::start("rust-analyzer", &[], dir.path())
            .await
            .expect("rust-analyzer must be installed");
        let init = tokio::time::timeout(Duration::from_secs(120), client.initialize(dir.path()))
            .await
            .expect("initialize timed out")
            .expect("initialize failed");
        assert!(init.sync_kind >= 1);

        let file = dir.path().join("src/lib.rs");
        client.open_document(&file, source).unwrap();

        // Poll project-level symbol search first: it only succeeds once
        // rust-analyzer finished loading the crate.
        let mut loaded = false;
        for attempt in 0..180 {
            tokio::time::sleep(Duration::from_millis(1000)).await;
            match client
                .request("workspace/symbol", json!({ "query": "greet" }))
                .await
            {
                Ok(Value::Array(items)) if !items.is_empty() => {
                    eprintln!("project loaded after {}s", attempt + 1);
                    loaded = true;
                    break;
                }
                Ok(_) => {}
                Err(err) => eprintln!("symbol request failed: {err}"),
            }
            if (attempt + 1) % 10 == 0 {
                eprintln!("still loading after {}s", attempt + 1);
            }
        }
        assert!(loaded, "rust-analyzer did not load the project");

        // Poll go-to-definition on the `greet()` call until indexing is done.
        let mut locations = Vec::new();
        for attempt in 0..120 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            match client.definition(&file, 2, 27).await {
                Ok(found) => {
                    if !found.is_empty() {
                        eprintln!("definition resolved after {}ms", (attempt + 1) * 500);
                        locations = found;
                        break;
                    }
                }
                Err(err) => eprintln!("definition request failed: {err}"),
            }
        }
        assert!(
            !locations.is_empty(),
            "definition did not resolve within 60 seconds"
        );
        assert!(locations.iter().any(|location| location.range.start.line == 0));

        // Hover documentation (rustdoc) for the declared function.
        let mut hover = None;
        for _ in 0..10 {
            match client.hover(&file, 0, 9).await {
                Ok(found) if found.is_some() => {
                    hover = found;
                    break;
                }
                Ok(_) => {}
                Err(err) => eprintln!("hover failed: {err}"),
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        eprintln!("hover: {:?}", hover.as_deref().unwrap_or(""));
        assert!(hover.is_some(), "expected hover documentation");

        // Completion inside the call expression.
        let completions = client.completion(&file, 2, 27).await.unwrap();
        eprintln!("{} completion item(s)", completions.len());
        assert!(!completions.is_empty(), "expected completion suggestions");

        // References of `greet` (declaration + call).
        let references = client.references(&file, 0, 9).await.unwrap();
        eprintln!("{} reference(s)", references.len());
        assert!(references.len() >= 2, "expected declaration and call site");

        // Diagnostics: introduce a type error and wait for rust-analyzer.
        let broken = "pub fn greet() -> u32 { \"oops\" }\n\npub fn caller() -> u32 { greet() }\n";
        client.change_document(&file, broken).unwrap();
        let mut saw_error = false;
        for _ in 0..120 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            match client.pull_diagnostics(&file).await {
                Ok(diagnostics) if !diagnostics.is_empty() => {
                    eprintln!("diagnostic: {}", diagnostics[0].message);
                    saw_error = true;
                    break;
                }
                Ok(_) => {}
                Err(err) => eprintln!("diagnostic request failed: {err}"),
            }
        }
        assert!(saw_error, "no diagnostics received for the type error");

        client.close_document(&file).unwrap();
    }

    #[test]
    fn parses_location_shapes() {
        assert!(parse_locations(&Value::Null).is_empty());
        let single = json!({ "uri": "file:///a.rs", "range": {
            "start": { "line": 0, "character": 0 },
            "end": { "line": 0, "character": 1 } } });
        assert_eq!(parse_locations(&single).len(), 1);
        assert_eq!(parse_locations(&json!([single])).len(), 1);
        let link = json!({
            "targetUri": "file:///b.rs",
            "targetRange": { "start": { "line": 1, "character": 0 },
                             "end": { "line": 2, "character": 0 } },
            "targetSelectionRange": { "start": { "line": 1, "character": 2 },
                                      "end": { "line": 1, "character": 4 } }
        });
        let parsed = parse_locations(&link);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].range.start.character, 2);
    }
}
