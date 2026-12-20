//! Model provider abstraction and an OpenAI-compatible implementation.
//!
//! The agent engine only depends on [`ModelProvider`]; switching between
//! cloud and local models never touches tools or modes.

use std::future::Future;
use std::pin::Pin;

use rustcraft_core::config::ProviderConfig;
use serde_json::{Value, json};

use crate::{
    AgentError,
    chat::{ChatMessage, ChatRequest, ModelResponse, Role, ToolCall},
};

/// Boxed future returned by providers.
pub type ProviderFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ModelResponse, AgentError>> + Send + 'a>>;

/// A chat model backend.
pub trait ModelProvider: Send + Sync {
    /// Stable provider id, e.g. `ollama`.
    fn id(&self) -> &str;
    /// Model identifier sent with requests.
    fn model(&self) -> &str;
    /// Run one completion.
    fn complete<'a>(&'a self, request: ChatRequest) -> ProviderFuture<'a>;
}

/// A known provider configuration suggestion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderPreset {
    pub id: &'static str,
    pub name: &'static str,
    /// OpenAI-compatible base URL (without `/chat/completions`).
    pub base_url: &'static str,
    /// Environment variable holding the API key (`None` for local servers).
    pub api_key_env: Option<&'static str>,
    pub default_model: &'static str,
    /// Availability note - RustCraft never assumes permanent free access.
    pub notes: &'static str,
}

/// Built-in provider presets. Free tiers change frequently; the notes say so.
pub const PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "ollama",
        name: "Ollama (local)",
        base_url: "http://localhost:11434/v1",
        api_key_env: None,
        default_model: "llama3.2",
        notes: "Runs locally; model availability depends on what you pulled.",
    },
    ProviderPreset {
        id: "lm-studio",
        name: "LM Studio (local)",
        base_url: "http://localhost:1234/v1",
        api_key_env: None,
        default_model: "local-model",
        notes: "Runs locally; any loaded OpenAI-compatible model works.",
    },
    ProviderPreset {
        id: "openrouter",
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        api_key_env: Some("OPENROUTER_API_KEY"),
        default_model: "openrouter/auto",
        notes: "Many models, some with free tiers; pricing varies per model.",
    },
    ProviderPreset {
        id: "groq",
        name: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        api_key_env: Some("GROQ_API_KEY"),
        default_model: "llama-3.3-70b-versatile",
        notes: "Fast inference; free tier is rate limited and may change.",
    },
    ProviderPreset {
        id: "gemini",
        name: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        api_key_env: Some("GEMINI_API_KEY"),
        default_model: "gemini-2.0-flash",
        notes: "OpenAI-compatible endpoint; free tier quotas may change.",
    },
    ProviderPreset {
        id: "openai",
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        api_key_env: Some("OPENAI_API_KEY"),
        default_model: "gpt-4o-mini",
        notes: "Paid API access.",
    },
];

/// Look up a preset by id.
pub fn preset(id: &str) -> Option<&'static ProviderPreset> {
    PRESETS.iter().find(|preset| preset.id == id)
}

/// OpenAI-compatible chat provider (works with most cloud and local servers).
pub struct OpenAiCompatibleProvider {
    id: String,
    model: String,
    base_url: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl OpenAiCompatibleProvider {
    pub fn new(
        id: impl Into<String>,
        model: impl Into<String>,
        base_url: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            model: model.into(),
            base_url: base_url.into(),
            api_key,
            client: reqwest::Client::new(),
        }
    }

    /// Build from stored configuration, reading the key from its env var.
    pub fn from_config(config: &ProviderConfig, model: &str) -> Self {
        let api_key = config
            .api_key_env
            .as_deref()
            .and_then(|variable| std::env::var(variable).ok())
            .filter(|key| !key.trim().is_empty());
        Self::new(config.id.clone(), model, config.base_url.clone(), api_key)
    }

    /// JSON body for a completion request (pure; unit tested).
    pub fn request_body(request: &ChatRequest) -> Value {
        let messages: Vec<Value> = request
            .messages
            .iter()
            .map(|message| {
                let mut object = serde_json::Map::new();
                object.insert(
                    "role".into(),
                    json!(match message.role {
                        Role::System => "system",
                        Role::User => "user",
                        Role::Assistant => "assistant",
                        Role::Tool => "tool",
                    }),
                );
                if let Some(content) = &message.content {
                    object.insert("content".into(), json!(content));
                }
                if let Some(calls) = &message.tool_calls {
                    object.insert(
                        "tool_calls".into(),
                        json!(calls
                            .iter()
                            .map(|call| json!({
                                "id": call.id,
                                "type": "function",
                                "function": {
                                    "name": call.name,
                                    "arguments": call.arguments.to_string(),
                                }
                            }))
                            .collect::<Vec<_>>()),
                    );
                }
                if let Some(call_id) = &message.tool_call_id {
                    object.insert("tool_call_id".into(), json!(call_id));
                }
                Value::Object(object)
            })
            .collect();

        let mut body = json!({
            "model": request.model,
            "messages": messages,
            "temperature": request.temperature,
        });
        if !request.tools.is_empty() {
            body["tools"] = json!(request
                .tools
                .iter()
                .map(|tool| json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.input_schema,
                    }
                }))
                .collect::<Vec<_>>());
        }
        body
    }
}

impl ModelProvider for OpenAiCompatibleProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn complete<'a>(&'a self, request: ChatRequest) -> ProviderFuture<'a> {
        Box::pin(async move {
            let url = format!(
                "{}/chat/completions",
                self.base_url.trim_end_matches('/')
            );
            let mut http = self
                .client
                .post(url)
                .header("Content-Type", "application/json")
                .json(&Self::request_body(&request));
            if let Some(key) = &self.api_key {
                http = http.bearer_auth(key);
            }
            let response = http
                .send()
                .await
                .map_err(|err| AgentError::Provider(err.to_string()))?;
            let status = response.status();
            let body: Value = response
                .json()
                .await
                .map_err(|err| AgentError::Provider(err.to_string()))?;
            if !status.is_success() {
                return Err(AgentError::Provider(format!("{status}: {body}")));
            }
            parse_response_body(&body)
        })
    }
}

/// Parse an OpenAI-style chat completion response.
pub fn parse_response_body(body: &Value) -> Result<ModelResponse, AgentError> {
    let message = body
        .pointer("/choices/0/message")
        .ok_or_else(|| AgentError::Provider("response contains no choices".into()))?;
    let content = message
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let tool_calls = message
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|calls| {
            calls
                .iter()
                .filter_map(|call| {
                    let function = call.get("function")?;
                    let name = function.get("name")?.as_str()?.to_string();
                    let raw_arguments = function
                        .get("arguments")
                        .and_then(Value::as_str)
                        .unwrap_or("{}");
                    let arguments = serde_json::from_str(raw_arguments)
                        .unwrap_or_else(|_| Value::Object(Default::default()));
                    Some(ToolCall {
                        id: call
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        name,
                        arguments,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(ModelResponse {
        content,
        tool_calls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{ChatMessage, ToolSpec};
    use serde_json::json;

    fn request() -> ChatRequest {
        ChatRequest {
            model: "demo-model".into(),
            messages: vec![
                ChatMessage::system("be helpful"),
                ChatMessage::user("read the file"),
                ChatMessage::assistant_tool_calls(
                    None,
                    vec![ToolCall {
                        id: "call-1".into(),
                        name: "read_file".into(),
                        arguments: json!({ "path": "src/main.rs" }),
                    }],
                ),
                ChatMessage::tool("call-1", "fn main() {}"),
            ],
            tools: vec![ToolSpec {
                name: "read_file".into(),
                description: "Read a file".into(),
                input_schema: json!({ "type": "object" }),
            }],
            temperature: 0.2,
        }
    }

    #[test]
    fn builds_openai_request_body() {
        let body = OpenAiCompatibleProvider::request_body(&request());
        assert_eq!(body["model"], "demo-model");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][2]["tool_calls"][0]["function"]["name"], "read_file");
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\"src/main.rs\"}"
        );
        assert_eq!(body["messages"][3]["tool_call_id"], "call-1");
        assert_eq!(body["tools"][0]["function"]["name"], "read_file");
    }

    #[test]
    fn parses_tool_calls_from_response() {
        let body = json!({
            "choices": [{
                "message": {
                    "content": "Let me look.",
                    "tool_calls": [{
                        "id": "call-9",
                        "type": "function",
                        "function": { "name": "read_file", "arguments": "{\"path\":\"a.rs\"}" }
                    }]
                }
            }]
        });
        let response = parse_response_body(&body).unwrap();
        assert_eq!(response.content, "Let me look.");
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].name, "read_file");
        assert_eq!(response.tool_calls[0].arguments["path"], "a.rs");
    }

    #[test]
    fn parses_plain_content() {
        let body = json!({ "choices": [{ "message": { "content": "done" } }] });
        let response = parse_response_body(&body).unwrap();
        assert_eq!(response.content, "done");
        assert!(response.tool_calls.is_empty());
    }

    #[test]
    fn missing_choices_is_an_error() {
        assert!(parse_response_body(&json!({})).is_err());
    }

    #[test]
    fn presets_are_unique_and_complete() {
        let mut ids: Vec<&str> = PRESETS.iter().map(|preset| preset.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len());
        for preset in PRESETS {
            assert!(preset.base_url.starts_with("http"));
            assert!(!preset.default_model.is_empty());
            assert!(!preset.notes.is_empty());
        }
        assert!(preset("ollama").is_some());
        assert!(preset("nope").is_none());
    }
}
