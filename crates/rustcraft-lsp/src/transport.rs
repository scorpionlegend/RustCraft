//! JSON-RPC framing for language servers (Content-Length headers).

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Read one LSP message. Returns `None` at end of stream.
pub async fn read_message<R>(reader: &mut R) -> std::io::Result<Option<Value>>
where
    R: AsyncBufRead + Unpin,
{
    let mut content_length: Option<usize> = None;

    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await?;
        if read == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            content_length = value.trim().parse().ok();
        }
        // Other headers (Content-Type) are ignored.
    }

    let length = content_length.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "missing Content-Length")
    })?;
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).await?;
    let value = serde_json::from_slice(&body)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    Ok(Some(value))
}

/// Write one LSP message with its header.
pub async fn write_message<W>(writer: &mut W, message: &Value) -> std::io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    let body = serde_json::to_vec(message)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    writer
        .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
        .await?;
    writer.write_all(&body).await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{BufReader, duplex};

    #[tokio::test]
    async fn frames_roundtrip() {
        let (mut client, server) = duplex(4096);
        let message = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
        write_message(&mut client, &message).await.unwrap();

        let mut reader = BufReader::new(server);
        let received = read_message(&mut reader).await.unwrap().unwrap();
        assert_eq!(received, message);
    }

    #[tokio::test]
    async fn reads_multiple_messages() {
        let (mut client, server) = duplex(4096);
        write_message(&mut client, &json!({"id": 1})).await.unwrap();
        write_message(&mut client, &json!({"id": 2})).await.unwrap();

        let mut reader = BufReader::new(server);
        assert_eq!(read_message(&mut reader).await.unwrap().unwrap()["id"], 1);
        assert_eq!(read_message(&mut reader).await.unwrap().unwrap()["id"], 2);
    }

    #[tokio::test]
    async fn eof_returns_none() {
        let (client, server) = duplex(64);
        drop(client);
        let mut reader = BufReader::new(server);
        assert!(read_message(&mut reader).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn missing_length_is_an_error() {
        use tokio::io::AsyncWriteExt;
        let (mut client, server) = duplex(64);
        client.write_all(b"Content-Type: application/json\r\n\r\n{}").await.unwrap();
        let mut reader = BufReader::new(server);
        assert!(read_message(&mut reader).await.is_err());
    }
}
