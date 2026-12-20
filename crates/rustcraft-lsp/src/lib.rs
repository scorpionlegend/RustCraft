//! LSP client for RustCraft.
//!
//! Speaks JSON-RPC over stdio with any language server (rust-analyzer is the
//! intended server). Editor-facing features: document synchronization,
//! published diagnostics, completion, go to definition and find references.
//!
//! [`client::LspClient::connect`] accepts arbitrary async reader/writer pairs,
//! which keeps the protocol testable without launching a real server.

pub mod client;
pub mod transport;
pub mod types;

pub use client::{InitializeResult, LspClient, LspError, PublishedDiagnostics};
pub use types::{
    CompletionItem, Diagnostic, Location, Position, Range, path_to_uri, uri_to_path,
};
