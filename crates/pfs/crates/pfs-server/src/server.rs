use bytes::BytesMut;
use pfs_common::protocol::*;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::process_manager::ProcessManager;

/// Run the IPC server that accepts client connections
pub async fn run_ipc_server(addr: String, pm: Arc<ProcessManager>) -> anyhow::Result<()> {
    let listener = TcpListener::bind(&addr).await?;
    tracing::info!("IPC server listening on {addr}");

    loop {
        let (stream, peer) = listener.accept().await?;
        tracing::info!("new connection from {peer}");
        let pm = pm.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_connection(stream, pm).await {
                tracing::error!("connection error: {e}");
            }
        });
    }
}

async fn handle_connection(
    mut stream: tokio::net::TcpStream,
    pm: Arc<ProcessManager>,
) -> anyhow::Result<()> {
    let mut buf = BytesMut::with_capacity(4096);

    loop {
        // Try to decode a message from the buffer
        let msg = loop {
            if let Some(msg) = WireMessage::decode(&mut buf)? {
                break msg;
            }
            // Need more data
            let n = stream.read_buf(&mut buf).await?;
            if n == 0 {
                return Ok(()); // Connection closed
            }
        };

        // Handle the message
        let response = handle_message(msg, &pm).await;
        let resp_bytes = response.encode();
        stream.write_all(&resp_bytes).await?;
    }
}

async fn handle_message(msg: WireMessage, pm: &Arc<ProcessManager>) -> WireMessage {
    let result = match msg.msg_type {
        TYPE_SPAWN_REQ => handle_spawn(msg, pm).await,
        TYPE_SEND_REQ => handle_send(msg, pm).await,
        TYPE_LIST_REQ => handle_list(msg, pm).await,
        TYPE_KILL_REQ => handle_kill(msg, pm).await,
        TYPE_STATUS_REQ => handle_status(msg, pm).await,
        TYPE_RESIZE_REQ => handle_resize(msg, pm).await,
        _ => Ok(error_response(&format!(
            "unknown message type: 0x{:02X}",
            msg.msg_type
        ))),
    };

    match result {
        Ok(wm) => wm,
        Err(e) => error_response(&format!("{e:#}")),
    }
}

async fn handle_spawn(msg: WireMessage, pm: &Arc<ProcessManager>) -> anyhow::Result<WireMessage> {
    let req: SpawnRequest = msg.decode_payload()?;
    let (pid, os_pid, proc_dir) = pm.spawn(&req.proc_base, req.args).await?;
    let resp = SpawnResponse {
        pid,
        os_pid,
        proc_dir,
    };
    Ok(WireMessage::new(
        TYPE_SPAWN_RESP,
        serde_json::to_vec(&resp)?,
    ))
}

async fn handle_send(msg: WireMessage, pm: &Arc<ProcessManager>) -> anyhow::Result<WireMessage> {
    let req: SendRequest = msg.decode_payload()?;
    let ok = pm.send(&req.proc_base, req.pid, req.data).await;
    let resp = SendResponse { ok };
    Ok(WireMessage::new(TYPE_SEND_RESP, serde_json::to_vec(&resp)?))
}

async fn handle_list(msg: WireMessage, pm: &Arc<ProcessManager>) -> anyhow::Result<WireMessage> {
    let req: ListRequest = msg.decode_payload()?;
    let processes = pm.list(req.proc_base.as_deref()).await;
    let resp = ListResponse { processes };
    Ok(WireMessage::new(TYPE_LIST_RESP, serde_json::to_vec(&resp)?))
}

async fn handle_kill(msg: WireMessage, pm: &Arc<ProcessManager>) -> anyhow::Result<WireMessage> {
    let req: KillRequest = msg.decode_payload()?;
    let ok = pm.kill(&req.proc_base, req.pid, req.signal).await;
    let resp = KillResponse { ok };
    Ok(WireMessage::new(TYPE_KILL_RESP, serde_json::to_vec(&resp)?))
}

async fn handle_status(msg: WireMessage, pm: &Arc<ProcessManager>) -> anyhow::Result<WireMessage> {
    let req: StatusRequest = msg.decode_payload()?;
    let info = pm.get_status(&req.proc_base, req.pid).await;
    let resp = StatusResponse { info };
    Ok(WireMessage::new(
        TYPE_STATUS_RESP,
        serde_json::to_vec(&resp)?,
    ))
}

async fn handle_resize(msg: WireMessage, pm: &Arc<ProcessManager>) -> anyhow::Result<WireMessage> {
    let req: ResizeRequest = msg.decode_payload()?;
    let ok = pm.resize(&req.proc_base, req.pid, req.rows, req.cols).await;
    let resp = ResizeResponse { ok };
    Ok(WireMessage::new(
        TYPE_RESIZE_RESP,
        serde_json::to_vec(&resp)?,
    ))
}

fn error_response(message: &str) -> WireMessage {
    let resp = ErrorResponse {
        message: message.to_string(),
    };
    WireMessage::new(TYPE_ERROR, serde_json::to_vec(&resp).unwrap_or_default())
}
