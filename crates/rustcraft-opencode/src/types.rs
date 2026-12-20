//! Wire types for the OpenCode HTTP API.
//!
//! Only the fields RustCraft needs are modelled; OpenCode returns more and
//! serde ignores unknown fields. Everything is `Deserialize` and never
//! `Serialize` unless RustCraft sends it back.

use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

/// `GET /api/info`
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ServerInfo {
    pub version: String,
    #[serde(default)]
    pub pid: u64,
    #[serde(default)]
    pub urls: Vec<String>,
}

/// One price tier of a model, in USD per million tokens.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModelCost {
    #[serde(default)]
    pub input: f64,
    #[serde(default)]
    pub output: f64,
}

/// One entry of `GET /api/model`.
#[derive(Clone, Debug, Deserialize)]
pub struct ModelInfo {
    /// Provider-unique model key, suitable for [`ModelRef::id`].
    pub id: String,
    /// Underlying model name exposed by the provider.
    #[serde(rename = "modelID")]
    pub model_id: String,
    #[serde(rename = "providerID")]
    pub provider_id: String,
    pub name: String,
    #[serde(default)]
    pub cost: Vec<ModelCost>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl ModelInfo {
    /// A model is free only when OpenCode published at least one price tier
    /// and every tier costs nothing. Unknown pricing is never called free.
    pub fn is_free(&self) -> bool {
        !self.cost.is_empty()
            && self
                .cost
                .iter()
                .all(|cost| cost.input == 0.0 && cost.output == 0.0)
    }

    /// Reference used to select the model for a session.
    pub fn reference(&self) -> ModelRef {
        ModelRef {
            id: self.id.clone(),
            provider_id: self.provider_id.clone(),
        }
    }

    /// Display label; free models are marked so the user can spot them.
    pub fn label(&self) -> String {
        if self.is_free() {
            format!("{} (Free)", self.name)
        } else {
            self.name.clone()
        }
    }
}

/// Identifies a model inside a provider.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelRef {
    pub id: String,
    #[serde(rename = "providerID")]
    pub provider_id: String,
}

/// The subset of `Session.Info` RustCraft displays.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub model: Option<ModelRef>,
}

/// A pending permission request (`permission.asked` / `GET /api/permission/request`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PermissionRequest {
    pub id: String,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    /// What the agent wants to do, e.g. `edit`, `bash`.
    pub action: String,
    /// Files, commands or URLs the action touches.
    #[serde(default)]
    pub resources: Vec<String>,
    /// Optional human-readable explanation from OpenCode.
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

impl PermissionRequest {
    /// One-line description for the permission card.
    pub fn summary(&self) -> String {
        match (self.action.as_str(), self.resources.first()) {
            (action, Some(resource)) => format!("{action}: {resource}"),
            (action, None) => action.to_string(),
        }
    }
}

/// How the user answered a permission request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionDecision {
    /// Allow this one request.
    Once,
    /// Allow and remember for the session.
    Always,
    /// Refuse.
    Reject,
}

impl PermissionDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Always => "always",
            Self::Reject => "reject",
        }
    }
}

/// One stored session message (`GET /api/session/{id}/message`).
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SessionMessage {
    User {
        id: String,
        text: String,
    },
    Assistant {
        id: String,
        #[serde(default)]
        content: Vec<AssistantPart>,
        #[serde(default)]
        error: Option<serde_json::Value>,
    },
    /// Tool output, synthetic prompts, idle markers, ... shown elsewhere.
    #[serde(other)]
    Other,
}

/// A piece of an assistant message.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AssistantPart {
    Text {
        text: String,
    },
    Reasoning {
        text: String,
    },
    Tool {
        id: String,
        name: String,
        #[serde(default)]
        state: serde_json::Value,
    },
    #[serde(other)]
    Other,
}

/// What a chat bubble represents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatItemKind {
    User,
    Assistant,
    /// A tool call, shown in the activity stream.
    Tool,
    Error,
}

/// Backend-independent chat entry rendered by the AI panel.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatItem {
    pub kind: ChatItemKind,
    pub text: String,
    /// Expandable detail (tool output, error context, ...).
    pub detail: String,
}

impl ChatItem {
    pub fn new(kind: ChatItemKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            detail: String::new(),
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
}

impl SessionMessage {
    /// Flatten a stored message into displayable chat entries.
    pub fn chat_items(&self) -> Vec<ChatItem> {
        match self {
            SessionMessage::User { text, .. } => {
                vec![ChatItem::new(ChatItemKind::User, text.clone())]
            }
            SessionMessage::Assistant { content, error, .. } => {
                let mut items = Vec::new();
                for part in content {
                    match part {
                        AssistantPart::Text { text } => {
                            if !text.trim().is_empty() {
                                items.push(ChatItem::new(ChatItemKind::Assistant, text.clone()));
                            }
                        }
                        AssistantPart::Tool { name, state, .. } => {
                            let status = state
                                .get("status")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("running");
                            let detail = tool_content_text(state);
                            items.push(
                                ChatItem::new(ChatItemKind::Tool, format!("{name} ({status})"))
                                    .with_detail(detail),
                            );
                        }
                        AssistantPart::Reasoning { .. } | AssistantPart::Other => {}
                    }
                }
                if let Some(error) = error {
                    items.push(ChatItem::new(ChatItemKind::Error, error_text(error)));
                }
                items
            }
            SessionMessage::Other => Vec::new(),
        }
    }
}

/// Concatenate the text content of a tool state, if any.
fn tool_content_text(state: &serde_json::Value) -> String {
    let Some(parts) = state.get("content").and_then(serde_json::Value::as_array) else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|part| part.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Best-effort human-readable text for a structured error value.
pub fn error_text(error: &serde_json::Value) -> String {
    if let Some(message) = error.get("message").and_then(serde_json::Value::as_str) {
        return message.to_string();
    }
    if let Some(text) = error.as_str() {
        return text.to_string();
    }
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_models_require_known_zero_pricing() {
        let priced = |input: f64, output: f64| ModelInfo {
            id: "m".into(),
            model_id: "m".into(),
            provider_id: "p".into(),
            name: "M".into(),
            cost: vec![ModelCost { input, output }],
            enabled: true,
        };
        assert!(priced(0.0, 0.0).is_free());
        assert!(!priced(3.0, 15.0).is_free());
        let mut unknown = priced(0.0, 0.0);
        unknown.cost.clear();
        assert!(
            !unknown.is_free(),
            "unknown pricing must not be called free"
        );
    }

    #[test]
    fn messages_flatten_into_chat_items() {
        let raw = serde_json::json!({
            "id": "msg_1",
            "type": "assistant",
            "agent": "build",
            "model": { "id": "m", "providerID": "p" },
            "time": { "created": 1.0 },
            "content": [
                { "type": "text", "text": "Hello" },
                {
                    "type": "tool",
                    "id": "t1",
                    "name": "bash",
                    "state": {
                        "status": "completed",
                        "input": {},
                        "content": [{ "type": "text", "text": "ok" }]
                    },
                    "time": { "created": 1.0 }
                }
            ]
        });
        let message: SessionMessage = serde_json::from_value(raw).unwrap();
        let items = message.chat_items();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].kind, ChatItemKind::Assistant);
        assert_eq!(items[0].text, "Hello");
        assert_eq!(items[1].kind, ChatItemKind::Tool);
        assert!(items[1].text.contains("bash"));
        assert_eq!(items[1].detail, "ok");
    }

    #[test]
    fn user_messages_roundtrip() {
        let raw = serde_json::json!({
            "id": "msg_2",
            "type": "user",
            "text": "Fix the build",
            "time": { "created": 1.0 }
        });
        let message: SessionMessage = serde_json::from_value(raw).unwrap();
        let items = message.chat_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, ChatItemKind::User);
        assert_eq!(items[0].text, "Fix the build");
    }

    #[test]
    fn unknown_message_types_are_ignored() {
        let raw = serde_json::json!({ "id": "x", "type": "idle" });
        let message: SessionMessage = serde_json::from_value(raw).unwrap();
        assert!(message.chat_items().is_empty());
    }
}
