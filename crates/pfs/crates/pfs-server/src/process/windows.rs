use super::{final_status_after_exit, SpawnedProcess, StdinMessage};
use crate::terminal::{self, SharedVirtualTerminal};
use anyhow::Context;
use pfs_common::types::{ProcessStatus, PtySize, SpawnArgs};
use std::path::PathBuf;
use std::process::Command;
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
    let envs = args.envs.clone();

    let mut cmd = Command::new(&exe);
    cmd.args(&args.args);
    for (k, v) in &envs {
        cmd.env(k, v);
    }
    cmd.current_dir(&cwd);
    cmd.env("TERM", "xterm-256color");

    let mut options = conpty::ProcessOptions::default();
    options.set_console_size(Some((args.cols as i16, args.rows as i16)));
    let mut proc = options.spawn(cmd).context("spawn ConPTY process")?;
    let os_pid = proc.pid();
    let status = ProcessStatus { os_pid, ..status };
    let (stdin_tx, mut stdin_rx) = mpsc::channel::<StdinMessage>(64);

    let proc_dir_out = proc_dir.clone();
    let proc_dir_status = proc_dir.clone();
    let token_wait = token.clone();

    let join_handle = tokio::spawn(async move {
        let mut stdout = match proc.output().context("open ConPTY output") {
            Ok(output) => tokio::fs::File::from_std(output.into()),
            Err(e) => {
                tracing::error!("{e:#}");
                return;
            }
        };
        let mut stdin = match proc.input().context("open ConPTY input") {
            Ok(input) => tokio::fs::File::from_std(input.into()),
            Err(e) => {
                tracing::error!("{e:#}");
                return;
            }
        };

        let wait_handle = tokio::task::spawn_blocking(move || wait_for_process_exit(os_pid));
        tokio::pin!(wait_handle);

        let mut exit_code = None;
        let mut buf = vec![0u8; 8192];
        loop {
            tokio::select! {
                result = &mut wait_handle => {
                    exit_code = Some(match result {
                        Ok(Ok(code)) => code,
                        Ok(Err(e)) => {
                            tracing::error!("wait ConPTY process: {e:#}");
                            -1
                        }
                        Err(e) => {
                            tracing::error!("wait ConPTY task: {e}");
                            -1
                        }
                    });
                    break;
                }
                result = stdout.read(&mut buf) => {
                    match result {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Err(e) = terminal::commit_output(
                                &proc_dir_out,
                                &terminal,
                                &buf[..n],
                            ).await {
                                tracing::error!("write ConPTY output: {e}");
                            }
                        }
                        Err(e) => {
                            tracing::error!("read ConPTY output: {e}");
                            break;
                        }
                    }
                }
                msg = stdin_rx.recv() => {
                    let Some(msg) = msg else { break };
                    match msg {
                        StdinMessage::Data(data) => {
                            let data = normalize_conpty_input(&data);
                            if let Err(e) = stdin.write_all(&data).await {
                                tracing::error!("write ConPTY stdin: {e}");
                                break;
                            }
                        }
                        StdinMessage::Resize { rows, cols, completed } => {
                            let mut state = terminal.lock().await;
                            let previous = state.size();
                            let offset = state.source_end_offset();
                            let resized = if let Err(error) = terminal::append_resize_event(
                                &proc_dir_out,
                                offset,
                                rows,
                                cols,
                            ).await {
                                tracing::error!("record ConPTY resize: {error:#}");
                                false
                            } else if let Err(error) = proc.resize(cols as i16, rows as i16) {
                                tracing::error!("resize ConPTY: {error}");
                                if let Err(compensate_error) = terminal::append_resize_event(
                                    &proc_dir_out,
                                    offset,
                                    previous.rows,
                                    previous.cols,
                                ).await {
                                    tracing::error!(
                                        "record ConPTY resize rollback: {compensate_error:#}"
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
                _ = token_wait.cancelled() => break,
            }
        }

        if token_wait.is_cancelled() && proc.is_alive() {
            if let Err(e) = proc.exit(1) {
                tracing::error!("terminate ConPTY process: {e}");
            }
        }

        if exit_code.is_none() {
            exit_code = Some(match wait_handle.await {
                Ok(Ok(code)) => code,
                Ok(Err(e)) => {
                    tracing::error!("wait ConPTY process: {e:#}");
                    -1
                }
                Err(e) => {
                    tracing::error!("wait ConPTY task: {e}");
                    -1
                }
            });
        }

        // Closing ConPTY's original handles lets the cloned output reader reach EOF
        // after consuming the final buffered bytes.
        drop(stdin);
        drop(proc);

        match tokio::time::timeout(
            Duration::from_secs(2),
            drain_conpty_output(&mut stdout, &proc_dir_out, &terminal),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::error!("drain ConPTY output: {error:#}"),
            Err(_) => tracing::warn!("timed out draining final ConPTY output"),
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

async fn drain_conpty_output(
    stdout: &mut tokio::fs::File,
    proc_dir: &std::path::Path,
    terminal: &SharedVirtualTerminal,
) -> anyhow::Result<()> {
    let mut buf = vec![0u8; 8192];
    loop {
        let count = stdout.read(&mut buf).await?;
        if count == 0 {
            return Ok(());
        }
        terminal::commit_output(proc_dir, terminal, &buf[..count]).await?;
    }
}

fn wait_for_process_exit(pid: u32) -> anyhow::Result<i32> {
    use windows::Win32::Foundation::{CloseHandle, WAIT_FAILED};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    unsafe {
        let handle = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        )
        .with_context(|| format!("open process {pid} for wait"))?;

        let wait = WaitForSingleObject(handle, INFINITE);
        if wait == WAIT_FAILED {
            let _ = CloseHandle(handle);
            anyhow::bail!("WaitForSingleObject({pid}) failed");
        }

        let mut code = 0u32;
        let result = GetExitCodeProcess(handle, &mut code)
            .with_context(|| format!("get exit code for process {pid}"));
        let _ = CloseHandle(handle);
        result?;
        Ok(code as i32)
    }
}

fn normalize_conpty_input(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        match data[i] {
            b'\r' => {
                out.push(b'\r');
                if data.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            b'\n' => out.push(b'\r'),
            b => out.push(b),
        }
        i += 1;
    }
    out
}
