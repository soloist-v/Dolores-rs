use crate::config::Discovery;
use anyhow::{Context, Result, ensure};
use dolores_browser::MAX_MESSAGE_BYTES;
use futures_util::{SinkExt, StreamExt};
use std::{path::Path, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

// Chrome host -> extension is limited to 1 MiB. Commands stay below that;
// larger extension results travel in the opposite direction (bounded at 24 MiB).
pub const HOST_MESSAGE_LIMIT: usize = 1024 * 1024;

pub async fn read_frame(reader: &mut (impl AsyncRead + Unpin)) -> Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    let first = reader.read(&mut header[..1]).await?;
    if first == 0 {
        return Ok(None);
    }
    reader
        .read_exact(&mut header[1..])
        .await
        .context("Truncated native messaging header")?;
    let length = u32::from_ne_bytes(header) as usize;
    ensure!(
        length > 0 && length <= MAX_MESSAGE_BYTES,
        "Native message exceeds the protocol limit"
    );
    let mut buffer = vec![0; length];
    reader
        .read_exact(&mut buffer)
        .await
        .context("Truncated native messaging payload")?;
    serde_json::from_slice::<serde_json::Value>(&buffer).context("Native message is not JSON")?;
    Ok(Some(buffer))
}
pub async fn write_frame(writer: &mut (impl AsyncWrite + Unpin), message: &[u8]) -> Result<()> {
    ensure!(
        !message.is_empty() && message.len() <= HOST_MESSAGE_LIMIT,
        "Host command exceeds browser native messaging limit"
    );
    writer
        .write_all(&(message.len() as u32).to_ne_bytes())
        .await?;
    writer.write_all(message).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn write_message(writer: &mut (impl AsyncWrite + Unpin), message: &[u8]) -> Result<()> {
    ensure!(
        message.len() <= MAX_MESSAGE_BYTES,
        "Browser command exceeds bridge limit"
    );
    if message.len() <= HOST_MESSAGE_LIMIT {
        return write_frame(writer, message).await;
    }
    use base64::Engine;
    let id = uuid::Uuid::now_v7().to_string();
    let chunks = message.chunks(512 * 1024);
    let total = chunks.len();
    for (index, chunk) in chunks.enumerate() {
        let value = serde_json::json!({"type":"chunk","id":id,"index":index,"total":total,"data":base64::engine::general_purpose::STANDARD.encode(chunk)});
        write_frame(writer, value.to_string().as_bytes()).await?;
    }
    Ok(())
}

pub async fn run(directory: &Path) -> Result<()> {
    let (sender, mut incoming) = tokio::sync::mpsc::channel(8);
    // A dedicated thread makes framing cancellation-safe and lets the process
    // exit when the bridge disconnects even if the browser still holds stdin.
    std::thread::Builder::new()
        .name("native-messaging-input".into())
        .spawn(move || {
            use std::io::Read;
            let mut stdin = std::io::stdin().lock();
            loop {
                let message = (|| -> Result<Option<Vec<u8>>> {
                    let mut header = [0u8; 4];
                    if stdin.read(&mut header[..1])? == 0 {
                        return Ok(None);
                    }
                    stdin.read_exact(&mut header[1..])?;
                    let length = u32::from_ne_bytes(header) as usize;
                    ensure!(
                        length > 0 && length <= MAX_MESSAGE_BYTES,
                        "Native message exceeds bridge limit"
                    );
                    let mut bytes = vec![0; length];
                    stdin.read_exact(&mut bytes)?;
                    serde_json::from_slice::<serde_json::Value>(&bytes)?;
                    Ok(Some(bytes))
                })();
                let finished = !matches!(message, Ok(Some(_)));
                if sender.blocking_send(message).is_err() || finished {
                    break;
                }
            }
        })?;
    let mut stdout = tokio::io::stdout();
    // Read hello first: EOF must terminate a browser-owned host even while the
    // MCP server is absent, and nothing except framed JSON may reach stdout.
    let Some(hello) = incoming.recv().await.transpose()?.flatten() else {
        return Ok(());
    };
    // Configuration is independent of a running MCP server. The extension must
    // be able to bootstrap a client before runtime.json exists.
    let config = serde_json::json!({
        "type": "host_info",
        "mcpConfig": {"mcpServers": {"dolores-browser": {
            "command": std::env::current_exe()?,
            "args": ["serve", "--data-dir", std::path::absolute(directory)?, "--profiles", "all"]
        }}}
    });
    write_message(&mut stdout, config.to_string().as_bytes()).await?;
    let socket = {
        let connecting = async {
            let mut notified = false;
            loop {
                if let Ok(discovery) = Discovery::read(directory) {
                    let mut request = discovery.ws_url.into_client_request()?;
                    request.headers_mut().insert(
                        "Authorization",
                        format!("Bearer {}", discovery.token).parse()?,
                    );
                    if let Ok(Ok((socket, _))) = tokio::time::timeout(
                        Duration::from_secs(2),
                        tokio_tungstenite::connect_async(request),
                    )
                    .await
                    {
                        return Ok::<_, anyhow::Error>(socket);
                    }
                }
                if !notified {
                    let status = serde_json::json!({"type":"bridge_status", "status":"waiting_for_server", "message":"Copy the MCP configuration below into your MCP client to start the server."});
                    write_message(&mut stdout, status.to_string().as_bytes()).await?;
                    notified = true;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        };
        tokio::pin!(connecting);
        loop {
            tokio::select! {
                socket = &mut connecting => break socket?,
                // Changes before the first connection are invalidations, never
                // commands to queue/replay. Browser EOF must stop this relay promptly.
                message = incoming.recv() => if message.transpose()?.flatten().is_none() { return Ok(()); },
            }
        }
    };
    let (mut sink, mut stream) = socket.split();
    sink.send(Message::Text(String::from_utf8(hello)?.into()))
        .await?;
    loop {
        tokio::select! {
            message = incoming.recv() => match message.transpose()?.flatten() { Some(message) => sink.send(Message::Text(String::from_utf8(message)?.into())).await?, None => break },
            message = stream.next() => match message {
                Some(Ok(Message::Text(message))) => write_message(&mut stdout, message.as_bytes()).await?,
                Some(Ok(Message::Ping(data))) => sink.send(Message::Pong(data)).await?,
                Some(Ok(Message::Pong(_))) => {},
                _ => break,
            }
        }
    }
    let _ = sink.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn framing_handles_truncation_limits_and_clean_eof() {
        assert!(read_frame(&mut &[][..]).await.unwrap().is_none());
        assert!(read_frame(&mut &[3, 0][..]).await.is_err());
        assert!(
            read_frame(&mut &(u32::MAX.to_ne_bytes())[..])
                .await
                .is_err()
        );
        let message = br#"{"type":"ping"}"#;
        let mut output = Vec::new();
        write_frame(&mut output, message).await.unwrap();
        assert_eq!(
            read_frame(&mut &output[..]).await.unwrap().unwrap(),
            message
        );
        assert!(
            write_frame(&mut Vec::new(), &vec![b'x'; HOST_MESSAGE_LIMIT + 1])
                .await
                .is_err()
        );
    }
}
