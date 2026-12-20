//! AI coding agent engine for RustCraft.
//!
//! * [`mode`] - Ask / Plan / Code / Build / Debug / Review and their tool policies
//! * [`chat`] - provider-independent conversation types
//! * [`provider`] - model adapter trait plus an OpenAI-compatible implementation
//!   usable with OpenAI, OpenRouter, Groq, Gemini's compat endpoint, Ollama and
//!   any local server
//! * [`engine`] - the tool-calling loop and the permission broker

pub mod chat;
pub mod engine;
pub mod mode;
pub mod provider;

pub use chat::{ChatMessage, ChatRequest, ModelResponse, Role, ToolCall, ToolSpec};
pub use engine::{AgentEngine, AgentReply, AgentStep, PermissionBroker};
pub use mode::AgentMode;
pub use provider::{
    ModelProvider, OpenAiCompatibleProvider, PRESETS, ProviderPreset, parse_response_body,
};

/// Errors from the agent engine.
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("model provider error: {0}")]
    Provider(String),
    #[error("agent stopped after {steps} steps without a final answer")]
    StepLimit { steps: usize },
    #[error("unknown tool '{0}'")]
    UnknownTool(String),
}
