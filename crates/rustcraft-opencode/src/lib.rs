//! Rust client for the OpenCode HTTP API.
//!
//! RustCraft talks to an installed OpenCode instance over its documented HTTP
//! surface (the OpenAPI description is published at
//! <https://opencode.ai/docs/openapi.json>). Every request is scoped to the
//! currently opened project through the `location[directory]` query parameter,
//! so both AI backends work on the same workspace.
//!
//! * [`client`] - the HTTP client (sessions, prompts, models, permissions)
//! * [`events`] - server-sent event stream and its typed events
//! * [`types`] - wire types shared by both

pub mod client;
pub mod events;
pub mod types;

pub use client::OpenCodeClient;
pub use events::{EventStream, OpenCodeEvent};
pub use types::{
    ChatItem, ChatItemKind, ModelCost, ModelInfo, ModelRef, PermissionDecision, PermissionRequest,
    ServerInfo, SessionInfo, SessionMessage,
};

/// Errors returned by the OpenCode client.
#[derive(Debug, thiserror::Error)]
pub enum OpenCodeError {
    #[error("cannot reach the OpenCode server: {0}")]
    Http(#[from] reqwest::Error),
    #[error("OpenCode returned {status}: {body}")]
    Status { status: u16, body: String },
    #[error("unexpected OpenCode response: {0}")]
    Json(#[from] serde_json::Error),
}
