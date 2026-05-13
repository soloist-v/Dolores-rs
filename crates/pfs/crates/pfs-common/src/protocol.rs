use crate::types::{Pid, ProcessInfo, SpawnArgs};
use bytes::{Buf, BufMut, BytesMut};
use serde::{Deserialize, Serialize};
use std::io;

// ── Message type constants ──

pub const TYPE_SPAWN_REQ: u8 = 0x01;
pub const TYPE_SPAWN_RESP: u8 = 0x02;
pub const TYPE_SEND_REQ: u8 = 0x03;
pub const TYPE_SEND_RESP: u8 = 0x04;
pub const TYPE_LIST_REQ: u8 = 0x05;
pub const TYPE_LIST_RESP: u8 = 0x06;
pub const TYPE_KILL_REQ: u8 = 0x07;
pub const TYPE_KILL_RESP: u8 = 0x08;
pub const TYPE_STATUS_REQ: u8 = 0x09;
pub const TYPE_STATUS_RESP: u8 = 0x0A;
pub const TYPE_RESIZE_REQ: u8 = 0x0B;
pub const TYPE_RESIZE_RESP: u8 = 0x0C;
pub const TYPE_STREAM_REQ: u8 = 0x0D;
pub const TYPE_STREAM_DATA: u8 = 0x0E;
pub const TYPE_STREAM_END: u8 = 0x0F;
pub const TYPE_ERROR: u8 = 0xFF;

// ── Request payloads ──

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnRequest {
    /// Absolute normalized path of the client's `proc` directory (parents `{pid}/` entries).
    pub proc_base: String,
    pub args: SpawnArgs,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnResponse {
    pub pid: Pid,
    pub os_pid: u32,
    pub proc_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendRequest {
    pub proc_base: String,
    pub pid: Pid,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendResponse {
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListRequest {
    /// When set, only processes under this `proc/` directory path; omit for all workspaces known to server.
    pub proc_base: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListResponse {
    pub processes: Vec<ProcessInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KillRequest {
    pub proc_base: String,
    pub pid: Pid,
    pub signal: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KillResponse {
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusRequest {
    pub proc_base: String,
    pub pid: Pid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusResponse {
    pub info: Option<ProcessInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResizeRequest {
    pub proc_base: String,
    pub pid: Pid,
    pub rows: u16,
    pub cols: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResizeResponse {
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamRequest {
    pub proc_base: String,
    pub pid: Pid,
    pub file: String, // merged capture: use "stdout"; "stderr" kept as protocol alias for same stream (no separate stderr file)
    pub follow: bool,
    pub offset: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub message: String,
}

// ── Wire message: type (1 byte) + length (4 bytes, big-endian) + payload (JSON) ──

/// A decoded wire message
#[derive(Debug)]
pub struct WireMessage {
    pub msg_type: u8,
    pub payload: Vec<u8>,
}

impl WireMessage {
    pub fn new(msg_type: u8, payload: Vec<u8>) -> Self {
        Self { msg_type, payload }
    }

    /// Encode this message into bytes for sending
    pub fn encode(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(1 + 4 + self.payload.len());
        buf.put_u8(self.msg_type);
        buf.put_u32(self.payload.len() as u32);
        buf.extend_from_slice(&self.payload);
        buf
    }

    /// Try to decode a WireMessage from a BytesMut buffer.
    /// Returns Ok(Some(msg)) if a complete message is available,
    /// Ok(None) if more data is needed,
    /// Err on invalid data.
    pub fn decode(buf: &mut BytesMut) -> io::Result<Option<Self>> {
        if buf.len() < 5 {
            return Ok(None);
        }
        let payload_len = u32::from_be_bytes([buf[1], buf[2], buf[3], buf[4]]) as usize;
        let total = 5 + payload_len;
        if buf.len() < total {
            return Ok(None);
        }
        let msg_type = buf.get_u8();
        let _len = buf.get_u32();
        let payload = buf.split_to(payload_len).to_vec();
        Ok(Some(Self { msg_type, payload }))
    }

    /// Decode the payload into a specific type
    pub fn decode_payload<T: for<'de> Deserialize<'de>>(&self) -> io::Result<T> {
        serde_json::from_slice(&self.payload).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("failed to decode payload: {e}"),
            )
        })
    }
}

/// Helper to create a typed wire message
pub fn encode_msg<T: Serialize>(msg_type: u8, payload: &T) -> io::Result<Vec<u8>> {
    let data = serde_json::to_vec(payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    Ok(WireMessage::new(msg_type, data).encode())
}
