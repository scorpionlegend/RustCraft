//! `Content-Length` framed JSON transport (the DAP wire format).

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::client::DebugError;

/// Reads framed DAP messages from an async stream.
pub struct MessageReader<R> {
    reader: BufReader<R>,
}

impl<R: AsyncRead + Unpin> MessageReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
        }
    }

    /// Read one message; `None` at end of stream.
    pub async fn read(&mut self) -> Result<Option<Value>, DebugError> {
        let mut content_length: Option<usize> = None;
        loop {
            let mut line = String::new();
            let read = self.reader.read_line(&mut line).await?;
            if read == 0 {
                return Ok(None);
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    content_length = value.trim().parse().ok();
                }
            }
        }
        let Some(length) = content_length else {
            return Err(DebugError::Protocol(
                "message without a Content-Length header".into(),
            ));
        };
        let mut body = vec![0u8; length];
        self.reader.read_exact(&mut body).await?;
        let message = serde_json::from_slice(&body)
            .map_err(|err| DebugError::Protocol(format!("invalid JSON body: {err}")))?;
        Ok(Some(message))
    }
}

/// Writes framed DAP messages to an async stream.
pub struct MessageWriter<W> {
    writer: W,
}

impl<W: AsyncWrite + Unpin> MessageWriter<W> {
    pub fn new(writer: W) -> Self {
        Self { writer }
    }

    /// Write one message with its `Content-Length` header.
    pub async fn write(&mut self, message: &Value) -> Result<(), DebugError> {
        let body = serde_json::to_vec(message)
            .map_err(|err| DebugError::Protocol(format!("cannot encode message: {err}")))?;
        self.writer
            .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
            .await?;
        self.writer.write_all(&body).await?;
        self.writer.flush().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::duplex;

    use super::*;

    #[tokio::test]
    async fn frames_roundtrip() {
        let (client, adapter) = duplex(4096);
        let mut writer = MessageWriter::new(client);
        let mut reader = MessageReader::new(adapter);

        let message = json!({ "seq": 1, "type": "request", "command": "initialize" });
        writer.write(&message).await.unwrap();
        assert_eq!(reader.read().await.unwrap(), Some(message));
    }

    #[tokio::test]
    async fn reads_back_to_back_messages() {
        let (client, adapter) = duplex(4096);
        let mut writer = MessageWriter::new(client);
        let mut reader = MessageReader::new(adapter);

        writer.write(&json!({ "seq": 1 })).await.unwrap();
        writer.write(&json!({ "seq": 2 })).await.unwrap();
        assert_eq!(reader.read().await.unwrap(), Some(json!({ "seq": 1 })));
        assert_eq!(reader.read().await.unwrap(), Some(json!({ "seq": 2 })));
    }

    #[tokio::test]
    async fn end_of_stream_is_none() {
        let (client, adapter) = duplex(64);
        drop(client);
        let mut reader = MessageReader::new(adapter);
        assert_eq!(reader.read().await.unwrap(), None);
    }

    #[tokio::test]
    async fn missing_length_is_a_protocol_error() {
        use tokio::io::AsyncWriteExt;

        let (mut client, adapter) = duplex(256);
        client
            .write_all(b"Content-Type: application/json\r\n\r\n{}")
            .await
            .unwrap();
        let mut reader = MessageReader::new(adapter);
        assert!(matches!(
            reader.read().await,
            Err(DebugError::Protocol(_))
        ));
    }
}
