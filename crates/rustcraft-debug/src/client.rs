//! DAP client: request correlation and an event stream over any transport.

use std::{
    collections::HashMap,
    process::Stdio,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};

use serde_json::Value;
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    process::{Child, Command},
    runtime::Handle,
    sync::{broadcast, mpsc, oneshot},
    task::JoinHandle,
};

use crate::{
    protocol::{self, Event, Response},
    transport::{MessageReader, MessageWriter},
};

/// Errors from the debug adapter connection.
#[derive(Debug, Error)]
pub enum DebugError {
    #[error("debug adapter I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("debug adapter protocol error: {0}")]
    Protocol(String),
    #[error("debug adapter rejected the request: {0}")]
    Adapter(String),
    #[error("the debug adapter is not running")]
    Closed,
}

/// A running DAP connection.
///
/// Requests are correlated with their responses by sequence number; adapter
/// events are broadcast to every subscriber.
pub struct DebugClient {
    outgoing: mpsc::UnboundedSender<Value>,
    pending: std::sync::Arc<Mutex<HashMap<i64, oneshot::Sender<Response>>>>,
    events: broadcast::Sender<Event>,
    next_seq: AtomicI64,
    /// Set when the adapter is gone or the client was shut down.
    closed: std::sync::Arc<AtomicBool>,
    reader_task: JoinHandle<()>,
    writer_task: JoinHandle<()>,
    child: Mutex<Option<Child>>,
}

impl DebugClient {
    /// Start an adapter process (e.g. `lldb-dap`) and connect to it.
    pub fn spawn(handle: &Handle, command: &str, args: &[String]) -> Result<Self, DebugError> {
        let mut child = Command::new(command)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| DebugError::Protocol("adapter has no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| DebugError::Protocol("adapter has no stdout".into()))?;
        let client = Self::from_streams(handle, stdout, stdin);
        *client.child.lock().expect("dap child lock") = Some(child);
        Ok(client)
    }

    /// Connect over an arbitrary transport pair (tests, embedded adapters).
    pub fn from_streams<R, W>(handle: &Handle, reader: R, writer: W) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (outgoing, outgoing_rx) = mpsc::unbounded_channel::<Value>();
        let (events, _) = broadcast::channel(64);
        let pending: std::sync::Arc<Mutex<HashMap<i64, oneshot::Sender<Response>>>> =
            std::sync::Arc::default();
        let closed: std::sync::Arc<AtomicBool> = std::sync::Arc::default();

        let writer_task = handle.spawn(async move {
            let mut writer = MessageWriter::new(writer);
            let mut outgoing_rx = outgoing_rx;
            while let Some(message) = outgoing_rx.recv().await {
                if writer.write(&message).await.is_err() {
                    break;
                }
            }
        });

        let reader_pending = pending.clone();
        let reader_events = events.clone();
        let reader_closed = closed.clone();
        let reader_task = handle.spawn(async move {
            let mut reader = MessageReader::new(reader);
            loop {
                match reader.read().await {
                    Ok(Some(message)) => {
                        if let Some(response) = Response::from_message(&message) {
                            let sender = reader_pending
                                .lock()
                                .expect("dap pending lock")
                                .remove(&response.request_seq);
                            if let Some(sender) = sender {
                                let _ = sender.send(response);
                            }
                        } else if let Some(event) = Event::from_message(&message) {
                            let _ = reader_events.send(event);
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            // Mark the connection dead before unblocking waiters: a request
            // registered after this point sees `closed` and fails fast.
            reader_closed.store(true, Ordering::SeqCst);
            reader_pending.lock().expect("dap pending lock").clear();
        });

        Self {
            outgoing,
            pending,
            events,
            next_seq: AtomicI64::new(1),
            closed,
            reader_task,
            writer_task,
            child: Mutex::new(None),
        }
    }

    /// Subscribe to adapter events (`stopped`, `terminated`, `output`, ...).
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Send a request and await its response.
    pub async fn request(&self, command: &str, arguments: Value) -> Result<Response, DebugError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(DebugError::Closed);
        }
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = oneshot::channel();
        self.pending
            .lock()
            .expect("dap pending lock")
            .insert(seq, sender);
        if self
            .outgoing
            .send(protocol::request(seq, command, arguments))
            .is_err()
        {
            self.pending.lock().expect("dap pending lock").remove(&seq);
            return Err(DebugError::Closed);
        }
        // The adapter may have gone away between the first check and the
        // registration above; the reader only clears requests it saw.
        if self.closed.load(Ordering::SeqCst) {
            self.pending.lock().expect("dap pending lock").remove(&seq);
            return Err(DebugError::Closed);
        }
        let response = receiver.await.map_err(|_| DebugError::Closed)?;
        if !response.success {
            return Err(DebugError::Adapter(
                response
                    .message
                    .clone()
                    .unwrap_or_else(|| format!("{command} failed")),
            ));
        }
        Ok(response)
    }

    /// Close the connection and stop the adapter process.
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.reader_task.abort();
        self.writer_task.abort();
        if let Some(mut child) = self.child.lock().expect("dap child lock").take() {
            let _ = child.start_kill();
        }
        self.pending.lock().expect("dap pending lock").clear();
    }
}

impl Drop for DebugClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::{duplex, split};

    use super::*;

    struct Harness {
        client: std::sync::Arc<DebugClient>,
        adapter_in: MessageReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>,
        adapter_out: MessageWriter<tokio::io::WriteHalf<tokio::io::DuplexStream>>,
    }

    fn harness() -> Harness {
        let (client_end, adapter_end) = duplex(8192);
        let (client_read, client_write) = split(client_end);
        let (adapter_read, adapter_write) = split(adapter_end);
        let client = std::sync::Arc::new(DebugClient::from_streams(
            &Handle::current(),
            client_read,
            client_write,
        ));
        Harness {
            client,
            adapter_in: MessageReader::new(adapter_read),
            adapter_out: MessageWriter::new(adapter_write),
        }
    }

    #[tokio::test]
    async fn correlates_responses_by_request_seq() {
        let mut harness = harness();
        let request = tokio::spawn({
            let client = harness.client.clone();
            async move { client.request("stackTrace", json!({ "threadId": 1 })).await }
        });

        let message = harness.adapter_in.read().await.unwrap().unwrap();
        assert_eq!(message["command"], "stackTrace");
        harness
            .adapter_out
            .write(&json!({
                "type": "response", "request_seq": message["seq"], "command": "stackTrace",
                "success": true, "body": { "stackFrames": [ { "id": 1, "name": "main" } ] }
            }))
            .await
            .unwrap();

        let response = request.await.unwrap().unwrap();
        assert_eq!(response.body["stackFrames"][0]["name"], "main");
    }

    #[tokio::test]
    async fn out_of_order_responses_resolve_the_right_callers() {
        let mut harness = harness();
        let first = tokio::spawn({
            let client = harness.client.clone();
            async move { client.request("threads", json!({})).await }
        });
        let second = tokio::spawn({
            let client = harness.client.clone();
            async move { client.request("scopes", json!({ "frameId": 2 })).await }
        });

        let a = harness.adapter_in.read().await.unwrap().unwrap();
        let b = harness.adapter_in.read().await.unwrap().unwrap();
        // Answer the second request first.
        for message in [&b, &a] {
            harness
                .adapter_out
                .write(&json!({
                    "type": "response", "request_seq": message["seq"],
                    "command": message["command"], "success": true,
                    "body": { "command": message["command"] }
                }))
                .await
                .unwrap();
        }

        assert_eq!(first.await.unwrap().unwrap().body["command"], "threads");
        assert_eq!(second.await.unwrap().unwrap().body["command"], "scopes");
    }

    #[tokio::test]
    async fn events_are_broadcast_to_subscribers() {
        let mut harness = harness();
        let mut events = harness.client.subscribe();
        harness
            .adapter_out
            .write(&json!({
                "type": "event", "event": "stopped",
                "body": { "reason": "breakpoint", "threadId": 3 }
            }))
            .await
            .unwrap();
        let event = events.recv().await.unwrap();
        assert_eq!(event.event, "stopped");
        assert_eq!(event.body["threadId"], 3);
    }

    #[tokio::test]
    async fn failed_requests_report_the_adapter_message() {
        let mut harness = harness();
        let request = tokio::spawn({
            let client = harness.client.clone();
            async move { client.request("launch", json!({})).await }
        });
        let message = harness.adapter_in.read().await.unwrap().unwrap();
        harness
            .adapter_out
            .write(&json!({
                "type": "response", "request_seq": message["seq"], "command": "launch",
                "success": false, "message": "no such file"
            }))
            .await
            .unwrap();
        match request.await.unwrap() {
            Err(DebugError::Adapter(message)) => assert_eq!(message, "no such file"),
            other => panic!("expected an adapter error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn adapter_eof_unblocks_pending_requests() {
        let harness = harness();
        let request = tokio::spawn({
            let client = harness.client.clone();
            async move { client.request("continue", json!({})).await }
        });
        // Drop the adapter end of the pipe.
        drop(harness.adapter_in);
        drop(harness.adapter_out);
        assert!(matches!(request.await.unwrap(), Err(DebugError::Closed)));
    }

    #[tokio::test]
    async fn shutdown_kills_the_transport() {
        let harness = harness();
        harness.client.shutdown();
        let result = harness.client.request("threads", json!({})).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn spawn_reports_a_missing_adapter() {
        let result = DebugClient::spawn(
            &Handle::current(),
            "definitely-not-a-real-adapter-binary",
            &[],
        );
        assert!(matches!(result, Err(DebugError::Io(_))));
    }
}
