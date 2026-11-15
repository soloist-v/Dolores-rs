use dolores_browser_mcp::{
    config::{Discovery, write_json},
    native::{read_frame, write_frame},
};
use serde_json::{Value, json};
use std::{process::Stdio, time::Duration};

#[tokio::test]
async fn browser_eof_stops_native_relay_while_waiting_for_absent_or_stale_server() {
    for stale in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        if stale {
            write_json(
                &directory.path().join("runtime.json"),
                &Discovery {
                    protocol: 1,
                    http_url: "http://127.0.0.1:9".into(),
                    ws_url: "ws://127.0.0.1:9/bridge".into(),
                    token: "a".repeat(32),
                    pid: 0,
                },
            )
            .unwrap();
        }
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_dolores-browser-mcp"))
            .arg("native")
            .arg("--data-dir")
            .arg(directory.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        write_frame(
            &mut input,
            json!({"type":"hello", "hello":{}}).to_string().as_bytes(),
        )
        .await
        .unwrap();
        let info: Value = serde_json::from_slice(
            &tokio::time::timeout(
                Duration::from_secs(5),
                read_frame(child.stdout.as_mut().unwrap()),
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        )
        .unwrap();
        assert_eq!(info["type"], "host_info");
        assert_eq!(
            info["mcpConfig"]["mcpServers"]["dolores-browser"]["command"],
            json!(std::fs::canonicalize(env!("CARGO_BIN_EXE_dolores-browser-mcp")).unwrap())
        );
        assert_eq!(
            info["mcpConfig"]["mcpServers"]["dolores-browser"]["args"],
            json!(["serve", "--data-dir", directory.path(), "--profiles", "all"])
        );
        let status: Value = serde_json::from_slice(
            &tokio::time::timeout(
                Duration::from_secs(5),
                read_frame(child.stdout.as_mut().unwrap()),
            )
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        )
        .unwrap();
        assert_eq!(status["type"], "bridge_status");
        assert_eq!(status["status"], "waiting_for_server");
        assert!(child.try_wait().unwrap().is_none());
        drop(input);
        let result = tokio::time::timeout(Duration::from_secs(3), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}
