//! HTTP transport with local-access restrictions and bearer authentication.
//!
//! MCP over HTTP is meant for local clients, so the listener must be bound to
//! a loopback address and every request must carry `Authorization: Bearer
//! <token>`. The token is generated or configured by the host application and
//! never leaves the machine.

use std::{io, sync::Arc};

use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use crate::server::McpServer;

/// One parsed HTTP request.
struct HttpRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Serve MCP over HTTP until the listener fails.
///
/// Refuses listeners that are not bound to a loopback address: the server is
/// for local agents only.
pub async fn serve_http(
    server: Arc<McpServer>,
    listener: TcpListener,
    token: String,
) -> io::Result<()> {
    let addr = listener.local_addr()?;
    if !addr.ip().is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing to serve MCP on non-local address {addr}"),
        ));
    }
    if token.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the HTTP transport requires a non-empty bearer token",
        ));
    }
    loop {
        let (mut stream, _peer) = listener.accept().await?;
        let server = server.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let Some(request) = read_request(&mut stream).await.ok().flatten() else {
                return;
            };
            let response = respond(&server, &token, request).await;
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.flush().await;
        });
    }
}

/// Answer one request: routing, authentication, then JSON-RPC.
async fn respond(server: &McpServer, token: &str, request: HttpRequest) -> String {
    if request.method != "POST" {
        return reply(405, "Method Not Allowed", error_body("only POST is supported"));
    }
    if request.path != "/mcp" {
        return reply(404, "Not Found", error_body("unknown endpoint"));
    }
    let expected = format!("Bearer {token}");
    if request.header("authorization") != Some(expected.as_str()) {
        return reply(401, "Unauthorized", error_body("missing or invalid bearer token"));
    }
    let message: Value = match serde_json::from_slice(&request.body) {
        Ok(message) => message,
        Err(err) => {
            return reply(
                200,
                "OK",
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": err.to_string() },
                })
                .to_string(),
            );
        }
    };
    match server.handle(message).await {
        Some(response) => reply(200, "OK", response.to_string()),
        // Notifications are acknowledged without a body.
        None => "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
    }
}

fn error_body(message: &str) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": null,
        "error": { "code": -32000, "message": message },
    })
    .to_string()
}

fn reply(status: u16, reason: &str, body: String) -> String {
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Read one HTTP request (headers plus `Content-Length` body).
async fn read_request(stream: &mut tokio::net::TcpStream) -> io::Result<Option<HttpRequest>> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(position) = find_header_end(&buffer) {
            break position;
        }
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(&chunk[..read]);
    };

    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
        .collect();

    let content_length = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);

    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < content_length {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length);

    Ok(Some(HttpRequest {
        method,
        path,
        headers,
        body,
    }))
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
}

#[cfg(test)]
mod tests {
    use std::{net::SocketAddr, sync::Arc};

    use rustcraft_core::{permissions::PermissionManager, tools::ToolRegistry};
    use rustcraft_tools::register_default_tools;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    use super::*;

    fn server(dir: &std::path::Path) -> Arc<McpServer> {
        let mut registry = ToolRegistry::new();
        register_default_tools(&mut registry);
        Arc::new(McpServer::new(
            registry,
            dir,
            Arc::new(PermissionManager::new(dir)),
        ))
    }

    /// POST a JSON-RPC body, returning the raw HTTP response.
    async fn post(addr: SocketAddr, token: Option<&str>, body: &str) -> String {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let authorization = token
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n{authorization}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    const INITIALIZE: &str =
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;

    #[tokio::test]
    async fn http_requires_the_bearer_token() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(serve_http(server(dir.path()), listener, "secret".into()));

        // No token, then a wrong one: both are refused.
        assert!(post(addr, None, INITIALIZE).await.starts_with("HTTP/1.1 401"));
        assert!(
            post(addr, Some("wrong"), INITIALIZE)
                .await
                .starts_with("HTTP/1.1 401")
        );

        // The right token gets a JSON-RPC answer.
        let response = post(addr, Some("secret"), INITIALIZE).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains("\"protocolVersion\""), "{response}");
        task.abort();
    }

    #[tokio::test]
    async fn http_rejects_non_loopback_listeners() {
        let dir = tempfile::tempdir().unwrap();
        let listener = match TcpListener::bind("0.0.0.0:0").await {
            Ok(listener) => listener,
            Err(_) => return, // no wildcard binding in this environment
        };
        let result = serve_http(server(dir.path()), listener, "secret".into()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn http_rejects_an_empty_token() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let result = serve_http(server(dir.path()), listener, "  ".into()).await;
        assert!(result.is_err());
    }
}
