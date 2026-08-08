use super::{final_status_after_exit, SpawnedProcess, StdinMessage};
use crate::terminal::{self, SharedVirtualTerminal};
use pfs_common::types::{ProcessStatus, PtySize, SpawnArgs};
use pty_process::Command as PtyCommand;
use pty_process::Size;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub async fn spawn_process(
    args: SpawnArgs,
    proc_dir: PathBuf,
    status: ProcessStatus,
    token: CancellationToken,
    terminal: SharedVirtualTerminal,
) -> anyhow::Result<SpawnedProcess> {
    let exe = args.exe.clone();
    let cwd = args
        .cwd
        .clone()
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| ".".to_string());

    let (pty_master, pts) = pty_process::open()?;
    pty_master.resize(Size::new(args.rows, args.cols))?;

    let cmd_base = PtyCommand::new(&exe).args(&args.args);
    let cmd = args.envs.iter().fold(cmd_base, |c, (k, v)| c.env(k, v));

    let mut child = cmd
        .current_dir(&cwd)
        .env("TERM", "xterm-256color")
        .spawn(pts)?;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let os_pid = loop {
        if let Some(pid) = child.id() {
            break pid;
        }
        if std::time::Instant::now() > deadline {
            anyhow::bail!("timed out waiting for OS pid");
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    };
    let status = ProcessStatus { os_pid, ..status };

    let (mut pty_rx, mut pty_tx) = pty_master.into_split();
    let (stdin_tx, mut stdin_rx) = mpsc::channel::<StdinMessage>(64);

    let proc_dir_out = proc_dir.clone();
    let proc_dir_status = proc_dir.clone();
    let terminal_io = terminal.clone();
    let mut io_handle = tokio::spawn(async move {
        let mut buf = vec![0u8; 8192];
        loop {
            tokio::select! {
                n = pty_rx.read(&mut buf) => {
                    match n {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Err(e) = terminal::commit_output(
                                &proc_dir_out,
                                &terminal_io,
                                &buf[..n],
                            )
                            .await
                            {
                                tracing::error!("write PTY -> stdout: {e}");
                            }
                        }
                        Err(e) => {
                            tracing::error!("read PTY: {e}");
                            break;
                        }
                    }
                }
                msg = stdin_rx.recv() => {
                    let Some(msg) = msg else { break };
                    match msg {
                        StdinMessage::Data(data) => {
                            if let Err(e) = pty_tx.write_all(&data).await {
                                tracing::error!("write PTY stdin: {e}");
                                break;
                            }
                        }
                        StdinMessage::Resize { rows, cols, completed } => {
                            let mut state = terminal_io.lock().await;
                            let previous = state.size();
                            let offset = state.source_end_offset();
                            let resized = if let Err(error) = terminal::append_resize_event(
                                &proc_dir_out,
                                offset,
                                rows,
                                cols,
                            ).await {
                                tracing::error!("record PTY resize: {error:#}");
                                false
                            } else if let Err(error) = pty_tx.resize(Size::new(rows, cols)) {
                                tracing::error!("resize PTY: {error}");
                                if let Err(compensate_error) = terminal::append_resize_event(
                                    &proc_dir_out,
                                    offset,
                                    previous.rows,
                                    previous.cols,
                                ).await {
                                    tracing::error!(
                                        "record PTY resize rollback: {compensate_error:#}"
                                    );
                                }
                                false
                            } else {
                                state.resize(rows, cols);
                                if let Err(error) = super::super::file_writer::update_pty_size(
                                    &proc_dir_out,
                                    &PtySize { rows, cols },
                                ).await {
                                    tracing::error!("update pty_size: {error:#}");
                                }
                                true
                            };
                            let _ = completed.send(resized);
                        }
                    }
                }
            }
        }
        let _ = pty_tx.shutdown().await;
    });

    let token_wait = token.clone();
    let join_handle = tokio::spawn(async move {
        let exit_code = tokio::select! {
            result = child.wait() => match result {
                Ok(s) => s.code(),
                Err(e) => {
                    tracing::error!("wait child: {e}");
                    Some(-1)
                }
            },
            _ = token_wait.cancelled() => {
                let _ = child.kill().await;
                Some(-1)
            }
        };

        if tokio::time::timeout(Duration::from_secs(2), &mut io_handle)
            .await
            .is_err()
        {
            tracing::warn!("timed out draining final PTY output");
            io_handle.abort();
            let _ = io_handle.await;
        }

        if let Err(error) = terminal::snapshot_and_persist(&proc_dir_status, &terminal).await {
            tracing::error!("persist final terminal screen: {error:#}");
        }

        let final_status = final_status_after_exit(&status, exit_code, &token_wait);
        if let Err(e) =
            super::super::file_writer::update_status(&proc_dir_status, &final_status).await
        {
            tracing::error!("update status: {e}");
        }

        tracing::info!(
            "process {} (os_pid={}) finished: {:?}, exit={:?}",
            final_status.pid,
            final_status.os_pid,
            final_status.state,
            final_status.exit_code
        );
    });

    Ok(SpawnedProcess {
        os_pid,
        stdin_tx,
        join_handle,
    })
}
