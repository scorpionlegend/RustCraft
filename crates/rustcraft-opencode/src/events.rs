//! OpenCode event stream (`GET /api/event`, server-sent events).
//!
//! OpenCode streams one JSON event per SSE frame. RustCraft maps the subset it
//! renders (streaming text, tool calls, permission requests, execution state)
//! into [`OpenCodeEvent`] and ignores everything else.

use serde_json::Value;
use tokio::sync::mpsc;

use crate::types::{PermissionRequest, error_text};

/// A meaningful OpenCode server event.
#[derive(Clone, Debug, PartialEq)]
pub enum OpenCodeEvent {
    /// Initial event sent when the stream opens.
    Connected,
    /// A chunk of the assistant's streaming answer.
    TextDelta { session_id: String, delta: String },
    /// The agent started a tool call.
    ToolCalled {
        session_id: String,
        tool: String,
        detail: String,
    },
    /// A tool call finished successfully.
    ToolSucceeded {
        session_id: String,
        tool: String,
        detail: String,
    },
    /// A tool call failed.
    ToolFailed {
        session_id: String,
        tool: String,
        detail: String,
    },
    /// OpenCode needs the user to approve an action.
    PermissionAsked(PermissionRequest),
    /// A previously asked permission was answered.
    PermissionReplied {
        session_id: String,
        request_id: String,
    },
    /// The agent began processing a turn.
    ExecutionStarted { session_id: String },
    /// The turn finished.
    ExecutionSucceeded { session_id: String },
    /// The turn failed.
    ExecutionFailed { session_id: String, error: String },
    /// The session is idle and can accept new input.
    Idle { session_id: String },
    /// An event RustCraft does not render.
    Unknown,
}

/// Receiver half of the background SSE reader.
pub struct EventStream {
    receiver: mpsc::UnboundedReceiver<OpenCodeEvent>,
}

impl EventStream {
    pub(crate) fn new(receiver: mpsc::UnboundedReceiver<OpenCodeEvent>) -> Self {
        Self { receiver }
    }

    /// Next event, or `None` when the stream closed.
    pub async fn recv(&mut self) -> Option<OpenCodeEvent> {
        self.receiver.recv().await
    }
}

/// Split complete SSE frames out of `buffer` and forward the parsed events.
///
/// Incomplete trailing frames stay in `buffer` until more bytes arrive.
pub(crate) fn drain_frames(buffer: &mut String, sender: &mpsc::UnboundedSender<OpenCodeEvent>) {
    // Normalize line endings so a frame split across chunks still parses.
    if buffer.contains('\r') {
        *buffer = buffer.replace("\r\n", "\n");
    }
    while let Some(index) = buffer.find("\n\n") {
        let frame: String = buffer.drain(..index + 2).collect();
        if let Some(event) = parse_sse_frame(&frame) {
            if sender.send(event).is_err() {
                return;
            }
        }
    }
}

/// Parse one SSE frame. `data:` lines carry the JSON event.
pub(crate) fn parse_sse_frame(frame: &str) -> Option<OpenCodeEvent> {
    let mut data = String::new();
    for line in frame.lines() {
        let Some(rest) = line.strip_prefix("data:") else {
            continue;
        };
        if !data.is_empty() {
            data.push('\n');
        }
        data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
    }
    if data.is_empty() || data == "[DONE]" {
        return None;
    }
    let value: Value = serde_json::from_str(&data).ok()?;
    Some(map_event(&value))
}

/// Map one decoded event JSON value onto [`OpenCodeEvent`].
pub(crate) fn map_event(value: &Value) -> OpenCodeEvent {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    let session = || session_id(&data);

    match kind {
        "server.connected" => OpenCodeEvent::Connected,
        "session.text.delta" => OpenCodeEvent::TextDelta {
            session_id: session(),
            delta: string_field(&data, "delta"),
        },
        "session.tool.called" => OpenCodeEvent::ToolCalled {
            session_id: session(),
            tool: tool_name(&data),
            detail: compact_json(data.get("input")),
        },
        "session.tool.success" => OpenCodeEvent::ToolSucceeded {
            session_id: session(),
            tool: tool_name(&data),
            detail: content_text(&data),
        },
        "session.tool.failed" => OpenCodeEvent::ToolFailed {
            session_id: session(),
            tool: tool_name(&data),
            detail: data
                .get("error")
                .map(error_text)
                .unwrap_or_else(|| content_text(&data)),
        },
        "permission.asked" => match serde_json::from_value::<PermissionRequest>(data) {
            Ok(request) => OpenCodeEvent::PermissionAsked(request),
            Err(_) => OpenCodeEvent::Unknown,
        },
        "permission.replied" => OpenCodeEvent::PermissionReplied {
            session_id: session(),
            request_id: string_field(&data, "requestID"),
        },
        "session.execution.started" => OpenCodeEvent::ExecutionStarted {
            session_id: session(),
        },
        "session.execution.succeeded" => OpenCodeEvent::ExecutionSucceeded {
            session_id: session(),
        },
        "session.execution.failed" => OpenCodeEvent::ExecutionFailed {
            session_id: session(),
            error: data
                .get("error")
                .map(error_text)
                .unwrap_or_else(|| "the agent run failed".into()),
        },
        "session.idle" => OpenCodeEvent::Idle {
            session_id: session(),
        },
        _ => OpenCodeEvent::Unknown,
    }
}

fn session_id(data: &Value) -> String {
    string_field(data, "sessionID")
}

fn string_field(data: &Value, key: &str) -> String {
    data.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Tool name is not always on the event itself; check the known shapes.
fn tool_name(data: &Value) -> String {
    for candidate in [
        data.get("name"),
        data.get("tool"),
        data.get("native").and_then(|native| native.get("name")),
        data.get("native").and_then(|native| native.get("tool")),
    ] {
        if let Some(name) = candidate.and_then(Value::as_str) {
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    "tool".into()
}

/// Join text of a tool content array.
fn content_text(data: &Value) -> String {
    let Some(parts) = data.get("content").and_then(Value::as_array) else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

fn compact_json(value: Option<&Value>) -> String {
    match value {
        Some(Value::Null) | None => String::new(),
        Some(value) => {
            let text = value.to_string();
            if text.chars().count() > 400 {
                let truncated: String = text.chars().take(400).collect();
                format!("{truncated}…")
            } else {
                text
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(json: &str) -> OpenCodeEvent {
        parse_sse_frame(&format!("event: x\ndata: {json}\n\n")).expect("event")
    }

    #[test]
    fn parses_streaming_text() {
        let parsed = event(
            r#"{"id":"e1","type":"session.text.delta","data":{"sessionID":"ses_1","assistantMessageID":"m","ordinal":0,"delta":"Hi"}}"#,
        );
        assert_eq!(
            parsed,
            OpenCodeEvent::TextDelta {
                session_id: "ses_1".into(),
                delta: "Hi".into()
            }
        );
    }

    #[test]
    fn parses_permission_requests() {
        let parsed = event(
            r#"{"id":"e2","type":"permission.asked","data":{"id":"per_1","sessionID":"ses_1","action":"edit","resources":["src/main.rs"],"message":"Allow edit?"}}"#,
        );
        match parsed {
            OpenCodeEvent::PermissionAsked(request) => {
                assert_eq!(request.id, "per_1");
                assert_eq!(request.action, "edit");
                assert_eq!(request.resources, vec!["src/main.rs"]);
                assert_eq!(request.summary(), "edit: src/main.rs");
            }
            other => panic!("expected permission request, got {other:?}"),
        }
    }

    #[test]
    fn parses_tool_results() {
        let parsed = event(
            r#"{"id":"e3","type":"session.tool.success","data":{"sessionID":"ses_1","assistantMessageID":"m","id":"t1","content":[{"type":"text","text":"build ok"}],"executed":true}}"#,
        );
        assert_eq!(
            parsed,
            OpenCodeEvent::ToolSucceeded {
                session_id: "ses_1".into(),
                tool: "tool".into(),
                detail: "build ok".into()
            }
        );
    }

    #[test]
    fn ignores_unknown_events_and_garbage() {
        assert_eq!(
            event(r#"{"id":"e4","type":"something.else","data":{}}"#),
            OpenCodeEvent::Unknown
        );
        assert_eq!(parse_sse_frame("data: not json\n\n"), None);
        assert_eq!(parse_sse_frame("event: ping\n\n"), None);
    }

    #[test]
    fn drains_only_complete_frames() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let mut buffer = String::from(
            "data: {\"type\":\"session.idle\",\"data\":{\"sessionID\":\"s\"}}\n\ndata: {\"type\":\"session.idle\"",
        );
        drain_frames(&mut buffer, &sender);
        assert_eq!(buffer, "data: {\"type\":\"session.idle\"");
        assert_eq!(
            receiver.try_recv().unwrap(),
            OpenCodeEvent::Idle {
                session_id: "s".into()
            }
        );

        buffer.push_str(",\"data\":{\"sessionID\":\"s\"}}\n\n");
        drain_frames(&mut buffer, &sender);
        assert!(buffer.is_empty());
        assert_eq!(
            receiver.try_recv().unwrap(),
            OpenCodeEvent::Idle {
                session_id: "s".into()
            }
        );
    }
}
