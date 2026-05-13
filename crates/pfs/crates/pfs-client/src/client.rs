use bytes::BytesMut;
use pfs_common::protocol::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// IPC client for communicating with pfs-server
pub struct PfsClient {
    stream: TcpStream,
    buf: BytesMut,
}

impl PfsClient {
    /// Connect to the server
    pub async fn connect(addr: &str) -> anyhow::Result<Self> {
        let stream = TcpStream::connect(addr).await?;
        Ok(Self {
            stream,
            buf: BytesMut::with_capacity(4096),
        })
    }

    /// Send a request and wait for a response
    pub async fn request<T: for<'de> serde::Deserialize<'de>>(
        &mut self,
        msg_type: u8,
        payload: &impl serde::Serialize,
    ) -> anyhow::Result<T> {
        let data = encode_msg(msg_type, payload)?;
        self.stream.write_all(&data).await?;

        // Read response
        let msg = loop {
            if let Some(msg) = WireMessage::decode(&mut self.buf)? {
                break msg;
            }
            let n = self.stream.read_buf(&mut self.buf).await?;
            if n == 0 {
                anyhow::bail!("connection closed by server");
            }
        };

        if msg.msg_type == TYPE_ERROR {
            let err: ErrorResponse = msg.decode_payload()?;
            anyhow::bail!("server error: {}", err.message);
        }

        msg.decode_payload().map_err(|e| anyhow::anyhow!(e))
    }
}
