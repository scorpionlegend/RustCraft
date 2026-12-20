//! HTTP client for an OpenCode server.
//!
//! Every call carries `location[directory]`, OpenCode's documented way to run
//! a request against a specific project directory, so the agent works on the
//! same workspace that RustCraft has open.

use std::{path::PathBuf, time::Duration};

use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::json;
use tokio::sync::mpsc;

use crate::{
    OpenCodeError,
    events::{EventStream, drain_frames},
    types::{
        ModelInfo, ModelRef, PermissionDecision, PermissionRequest, ServerInfo, SessionInfo,
        SessionMessage,
    },
};

/// Default endpoint used by a local OpenCode background service.
pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:4096";

/// Async client for the OpenCode HTTP API.
#[derive(Clone)]
pub struct OpenCodeClient {
    http: reqwest::Client,
    base_url: String,
    location: Option<PathBuf>,
}

#[derive(serde::Deserialize)]
struct DataList<T> {
    data: Vec<T>,
}

#[derive(serde::Deserialize)]
struct DataItem<T> {
    data: T,
}

impl OpenCodeClient {
    /// Create a client for `base_url` (for example `http://127.0.0.1:4096`).
    pub fn new(base_url: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        Self {
            http,
            base_url: base_url.into(),
            location: None,
        }
    }

    /// Scope every request to `directory` (the opened RustCraft project).
    pub fn with_location(mut self, directory: impl Into<PathBuf>) -> Self {
        self.location = Some(directory.into());
        self
    }

    /// The configured server address.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), path);
        let mut request = self.http.request(method, url);
        if let Some(location) = &self.location {
            request = request.query(&[(
                "location[directory]",
                location.to_string_lossy().into_owned(),
            )]);
        }
        request
    }

    async fn json<T: DeserializeOwned>(
        request: reqwest::RequestBuilder,
    ) -> Result<T, OpenCodeError> {
        let response = request.send().await?;
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            return Err(OpenCodeError::Status {
                status: status.as_u16(),
                body,
            });
        }
        Ok(serde_json::from_str(&body)?)
    }

    async fn empty(request: reqwest::RequestBuilder) -> Result<(), OpenCodeError> {
        let response = request.send().await?;
        if response.status().is_success() {
            return Ok(());
        }
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        Err(OpenCodeError::Status { status, body })
    }

    /// Server identity and readiness (`GET /api/info`).
    pub async fn info(&self) -> Result<ServerInfo, OpenCodeError> {
        Self::json(self.request(Method::GET, "/api/info")).await
    }

    /// Every model OpenCode knows about, with pricing (`GET /api/model`).
    pub async fn models(&self) -> Result<Vec<ModelInfo>, OpenCodeError> {
        let list: DataList<ModelInfo> = Self::json(self.request(Method::GET, "/api/model")).await?;
        Ok(list.data)
    }

    /// Create a conversation bound to the current project directory.
    pub async fn create_session(
        &self,
        title: Option<&str>,
        model: Option<&ModelRef>,
    ) -> Result<SessionInfo, OpenCodeError> {
        let mut body = serde_json::Map::new();
        if let Some(title) = title {
            body.insert("title".into(), json!(title));
        }
        if let Some(model) = model {
            body.insert("model".into(), json!(model));
        }
        let item: DataItem<SessionInfo> = Self::json(
            self.request(Method::POST, "/api/session")
                .json(&serde_json::Value::Object(body)),
        )
        .await?;
        Ok(item.data)
    }

    /// Stored messages of a conversation, oldest first.
    pub async fn messages(&self, session_id: &str) -> Result<Vec<SessionMessage>, OpenCodeError> {
        let list: DataList<SessionMessage> =
            Self::json(self.request(Method::GET, &format!("/api/session/{session_id}/message")))
                .await?;
        Ok(list.data)
    }

    /// Send a user message; the agent starts running (unless it is busy).
    pub async fn prompt(&self, session_id: &str, text: &str) -> Result<(), OpenCodeError> {
        Self::empty(
            self.request(Method::POST, &format!("/api/session/{session_id}/prompt"))
                .json(&json!({ "text": text })),
        )
        .await
    }

    /// Select the model used by a conversation.
    pub async fn set_model(&self, session_id: &str, model: &ModelRef) -> Result<(), OpenCodeError> {
        Self::empty(
            self.request(Method::POST, &format!("/api/session/{session_id}/model"))
                .json(&json!({ "model": model })),
        )
        .await
    }

    /// Stop the current turn.
    pub async fn interrupt(&self, session_id: &str) -> Result<(), OpenCodeError> {
        Self::empty(self.request(
            Method::POST,
            &format!("/api/session/{session_id}/interrupt"),
        ))
        .await
    }

    /// Permissions OpenCode is waiting on.
    pub async fn pending_permissions(&self) -> Result<Vec<PermissionRequest>, OpenCodeError> {
        let list: DataList<PermissionRequest> =
            Self::json(self.request(Method::GET, "/api/permission/request")).await?;
        Ok(list.data)
    }

    /// Answer a permission request.
    pub async fn reply_permission(
        &self,
        session_id: &str,
        request_id: &str,
        decision: PermissionDecision,
    ) -> Result<(), OpenCodeError> {
        Self::empty(
            self.request(
                Method::POST,
                &format!("/api/session/{session_id}/permission/{request_id}/reply"),
            )
            .json(&json!({ "decision": decision.as_str() })),
        )
        .await
    }

    /// Subscribe to the server event stream.
    ///
    /// The returned stream ends when the connection closes; callers can
    /// reconnect by calling this again.
    pub async fn subscribe_events(&self) -> Result<EventStream, OpenCodeError> {
        let mut response = self.request(Method::GET, "/api/event").send().await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            return Err(OpenCodeError::Status { status, body });
        }

        let (sender, receiver) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut buffer = String::new();
            loop {
                match response.chunk().await {
                    Ok(Some(bytes)) => {
                        buffer.push_str(&String::from_utf8_lossy(&bytes));
                        drain_frames(&mut buffer, &sender);
                    }
                    Ok(None) | Err(_) => break,
                }
            }
        });
        Ok(EventStream::new(receiver))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    use super::*;

    /// Serve exactly one HTTP response so tests exercise the real transport.
    fn serve_once(status_line: &str, body: String) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let status_line = status_line.to_string();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn fetches_server_info() {
        let url = serve_once(
            "200 OK",
            r#"{"version":"2.0.0","pid":42,"urls":["http://127.0.0.1:4096"],"paths":{"tmp":"/tmp"}}"#
                .into(),
        );
        let client = OpenCodeClient::new(url);
        let info = client.info().await.unwrap();
        assert_eq!(info.version, "2.0.0");
        assert_eq!(info.pid, 42);
    }

    #[tokio::test]
    async fn lists_models_with_known_pricing() {
        let url = serve_once(
            "200 OK",
            r#"{"location":{"directory":"/p"},"data":[
                {"id":"fast","modelID":"fast-1","providerID":"acme","name":"Fast","cost":[{"input":0,"output":0,"cache":{"read":0,"write":0}}],"capabilities":{},"variants":[],"time":{"released":0},"status":"active","enabled":true,"limit":{"context":1000,"output":100}},
                {"id":"pro","modelID":"pro-1","providerID":"acme","name":"Pro","cost":[{"input":3,"output":15,"cache":{"read":1,"write":1}}],"capabilities":{},"variants":[],"time":{"released":0},"status":"active","enabled":true,"limit":{"context":1000,"output":100}}
            ]}"#
                .into(),
        );
        let client = OpenCodeClient::new(url);
        let models = client.models().await.unwrap();
        assert_eq!(models.len(), 2);
        assert!(models[0].is_free());
        assert_eq!(models[0].label(), "Fast (Free)");
        assert!(!models[1].is_free());
        assert_eq!(models[1].reference().provider_id, "acme");
    }

    #[tokio::test]
    async fn surfaces_error_status_and_body() {
        let url = serve_once("401 Unauthorized", r#"{"message":"bad password"}"#.into());
        let client = OpenCodeClient::new(url);
        match client.info().await {
            Err(OpenCodeError::Status { status, body }) => {
                assert_eq!(status, 401);
                assert!(body.contains("bad password"));
            }
            other => panic!("expected status error, got {other:?}"),
        }
    }
}
