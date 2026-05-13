use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::process_manager::ProcessManager;

/// Run a minimal HTTP server for the Web UI
pub async fn run_web_server(addr: String, pm: Arc<ProcessManager>) -> anyhow::Result<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind(&addr).await?;
    tracing::info!("Web UI listening on http://{addr}");

    loop {
        let (mut stream, _) = listener.accept().await?;
        let pm = pm.clone();

        tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            let n = match stream.read(&mut buf).await {
                Ok(n) if n > 0 => n,
                _ => return,
            };

            let request = String::from_utf8_lossy(&buf[..n]);
            let first_line = request.lines().next().unwrap_or("");
            let parts: Vec<&str> = first_line.split_whitespace().collect();
            let req_target = parts.get(1).unwrap_or(&"/");
            let (path_only, query) = split_target(req_target);

            let response = match path_only {
                "/" => serve_index(),
                "/api/processes" => {
                    let processes = pm.list(None).await;
                    json_response(&serde_json::to_string(&processes).unwrap())
                }
                "/api/process" => match parse_simple_query(query) {
                    Ok(qmap) => {
                        let pid = qmap
                            .get("pid")
                            .and_then(|s| pfs_common::types::parse_pid(s).ok());
                        let proc_base = qmap.get("proc_base").map(|s| s.clone());
                        if let (Some(pid), Some(proc_base)) = (pid, proc_base) {
                            if let Some(info) = pm.get_status(&proc_base, pid).await {
                                json_response(&serde_json::to_string(&info).unwrap())
                            } else {
                                not_found()
                            }
                        } else {
                            not_found()
                        }
                    }
                    Err(_) => not_found(),
                },
                "/files" => match parse_simple_query(query) {
                    Ok(qmap) => {
                        if let Some(encoded) = qmap.get("path") {
                            let decoded = urlencoding::decode(encoded).unwrap_or_default();
                            let file_path = PathBuf::from(decoded.as_ref());
                            if file_path.exists() && file_path.is_file() {
                                match tokio::fs::read(&file_path).await {
                                    Ok(data) => {
                                        let p = file_path.to_string_lossy();
                                        let content_type = if p.ends_with(".json")
                                            || p.ends_with("status")
                                            || p.ends_with("environ")
                                            || p.ends_with("cmdline")
                                            || p.ends_with("pty_size")
                                        {
                                            "application/json"
                                        } else {
                                            "text/plain; charset=utf-8"
                                        };
                                        http_response(200, content_type, &data)
                                    }
                                    Err(_) => not_found_bytes(),
                                }
                            } else {
                                not_found_bytes()
                            }
                        } else {
                            not_found_bytes()
                        }
                    }
                    Err(_) => not_found_bytes(),
                },
                _ => not_found(),
            };

            let _ = stream.write_all(&response).await;
        });
    }
}

fn split_target(target: &str) -> (&str, &str) {
    target
        .split_once('?')
        .map(|(p, q)| (p, q))
        .unwrap_or((target, ""))
}

fn parse_simple_query(query: &str) -> Result<HashMap<String, String>, ()> {
    let mut m = HashMap::new();
    if query.is_empty() {
        return Err(());
    }
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        m.insert(
            k.to_string(),
            urlencoding::decode(v).unwrap_or_default().into_owned(),
        );
    }
    Ok(m)
}

fn serve_index() -> Vec<u8> {
    let html = r#"<!DOCTYPE html>
<html>
<head>
    <title>PFS - Process File System</title>
    <style>
        body { font-family: monospace; background: #1a1a2e; color: #e0e0e0; padding: 20px; }
        h1 { color: #00d4aa; }
        table { border-collapse: collapse; width: 100%; margin-top: 20px; }
        th, td { border: 1px solid #333; padding: 8px 12px; text-align: left; word-break: break-all; max-width: 28em; }
        th { background: #16213e; color: #00d4aa; }
        tr:hover { background: #16213e; }
        .running { color: #00d4aa; }
        .exited { color: #888; }
        .killed { color: #ff6b6b; }
        .error { color: #ff6b6b; }
        #refresh { background: #16213e; color: #00d4aa; border: 1px solid #00d4aa; padding: 5px 15px; cursor: pointer; margin: 10px 0; }
        #refresh:hover { background: #00d4aa; color: #1a1a2e; }
    </style>
</head>
<body>
    <h1>PFS - Process File System</h1>
    <button id="refresh" onclick="loadProcesses()">Refresh</button>
    <table>
        <thead>
            <tr>
                <th>PID</th>
                <th>Name</th>
                <th>Command</th>
                <th>Proc base</th>
                <th>Status</th>
                <th>Uptime</th>
                <th>Started</th>
            </tr>
        </thead>
        <tbody id="processes"></tbody>
    </table>
    <script>
        function formatUptime(start) {
            const diff = Date.now() - new Date(start).getTime();
            const s = Math.floor(diff / 1000);
            if (s < 60) return s + 's';
            const m = Math.floor(s / 60);
            if (m < 60) return m + 'm ' + (s % 60) + 's';
            const h = Math.floor(m / 60);
            return h + 'h ' + (m % 60) + 'm';
        }
        function formatPid(pid) {
            return BigInt(pid).toString(16).padStart(32, '0');
        }
        async function loadProcesses() {
            const res = await fetch('/api/processes');
            const procs = await res.json();
            const tbody = document.getElementById('processes');
            tbody.innerHTML = procs.map(p => `
                <tr>
                    <td>${formatPid(p.pid)}</td>
                    <td>${p.name}</td>
                    <td>${p.command.join(' ')}</td>
                    <td>${p.proc_base}</td>
                    <td class="${p.state}">${p.state}${p.exit_code != null ? '(' + p.exit_code + ')' : ''}</td>
                    <td>${p.end_time ? 'done' : formatUptime(p.start_time)}</td>
                    <td>${new Date(p.start_time).toLocaleString()}</td>
                </tr>
            `).join('');
        }
        loadProcesses();
        setInterval(loadProcesses, 3000);
    </script>
</body>
</html>"#;
    http_response(200, "text/html; charset=utf-8", html.as_bytes())
}

fn json_response(json: &str) -> Vec<u8> {
    http_response(200, "application/json", json.as_bytes())
}

fn not_found() -> Vec<u8> {
    http_response(404, "text/plain", b"Not Found")
}

fn not_found_bytes() -> Vec<u8> {
    http_response(404, "text/plain", b"Not Found")
}

fn http_response(status: u16, content_type: &str, body: &[u8]) -> Vec<u8> {
    let status_text = match status {
        200 => "OK",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Unknown",
    };
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        status_text,
        content_type,
        body.len()
    );
    let mut resp = header.into_bytes();
    resp.extend_from_slice(body);
    resp
}
