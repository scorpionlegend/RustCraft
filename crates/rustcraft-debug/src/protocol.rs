//! DAP message shapes: requests, responses and events.
//!
//! Every message is a JSON object with a `type` field. Responses and events
//! keep their payloads as raw JSON - the UI renders whichever fields exist,
//! so no part of the schema is lost to a partial struct.

use serde_json::{Value, json};

/// A DAP event (e.g. `stopped`, `terminated`, `output`).
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub event: String,
    pub body: Value,
}

impl Event {
    /// Parse `message` when it is a DAP event.
    pub fn from_message(message: &Value) -> Option<Self> {
        if message.get("type").and_then(Value::as_str) != Some("event") {
            return None;
        }
        Some(Self {
            event: message.get("event")?.as_str()?.to_string(),
            body: message.get("body").cloned().unwrap_or(Value::Null),
        })
    }
}

/// A DAP response to a previously sent request.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub request_seq: i64,
    pub command: String,
    pub success: bool,
    pub message: Option<String>,
    pub body: Value,
}

impl Response {
    /// Parse `message` when it is a DAP response.
    pub fn from_message(message: &Value) -> Option<Self> {
        if message.get("type").and_then(Value::as_str) != Some("response") {
            return None;
        }
        Some(Self {
            request_seq: message.get("request_seq")?.as_i64()?,
            command: message
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            success: message
                .get("success")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            message: message
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string),
            body: message.get("body").cloned().unwrap_or(Value::Null),
        })
    }
}

/// Build a DAP request message.
pub fn request(seq: i64, command: &str, arguments: Value) -> Value {
    json!({
        "seq": seq,
        "type": "request",
        "command": command,
        "arguments": arguments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_events() {
        let event = Event::from_message(&json!({
            "seq": 1, "type": "event", "event": "stopped",
            "body": { "reason": "breakpoint", "threadId": 3 }
        }))
        .unwrap();
        assert_eq!(event.event, "stopped");
        assert_eq!(event.body["threadId"], 3);
        assert!(Event::from_message(&json!({ "type": "response" })).is_none());
    }

    #[test]
    fn parses_responses() {
        let response = Response::from_message(&json!({
            "seq": 2, "type": "response", "request_seq": 7, "command": "stackTrace",
            "success": true, "body": { "stackFrames": [] }
        }))
        .unwrap();
        assert_eq!(response.request_seq, 7);
        assert_eq!(response.command, "stackTrace");
        assert!(response.success);
        assert!(response.body["stackFrames"].is_array());
    }

    #[test]
    fn failed_responses_keep_the_message() {
        let response = Response::from_message(&json!({
            "type": "response", "request_seq": 1, "command": "launch",
            "success": false, "message": "no such file"
        }))
        .unwrap();
        assert!(!response.success);
        assert_eq!(response.message.as_deref(), Some("no such file"));
    }

    #[test]
    fn requests_have_the_dap_shape() {
        let message = request(4, "initialize", json!({ "adapterID": "lldb-dap" }));
        assert_eq!(message["seq"], 4);
        assert_eq!(message["type"], "request");
        assert_eq!(message["command"], "initialize");
        assert_eq!(message["arguments"]["adapterID"], "lldb-dap");
    }
}
