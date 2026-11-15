#![cfg(unix)]

use dolores_server::{Server, ServerOptions};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn host_builtins_are_available_on_the_first_query_and_after_restart() {
    use dolores_server::BuiltinInstaller;
    use std::io::Write;

    let home = tempfile::tempdir().unwrap();
    let manifest = json!({
        "protocol": 1, "id": "example.builtin", "version": "1.0.0", "name": "Bundled browser tools",
        "platforms": [format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)],
        "outputs": [{"kind": "browser_extension", "browser": "chrome", "profile": "${exe_dir}", "extensionId": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "key": "browser:builtin", "lifetime": "registered"}],
        "scripts": {"install": "install.sh", "verify": "verify.sh"}
    });
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in [
        ("manifest.yaml", serde_yaml::to_string(&manifest).unwrap()),
        ("install.sh", "exit 1".into()),
        ("verify.sh", "exit 1".into()),
    ] {
        archive
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(body.as_bytes()).unwrap();
    }
    let installers = Box::leak(Box::new([BuiltinInstaller {
        id: "example.builtin",
        archive: Box::leak(archive.finish().unwrap().into_inner().into_boxed_slice()),
    }]));
    for _ in 0..2 {
        let mut server = Server::start(ServerOptions {
            data_home: Some(home.path().join("data")),
            builtin_installers: installers,
            ..Default::default()
        })
        .await
        .unwrap();
        let client = reqwest::Client::new();
        let overview: Value = client
            .post(format!(
                "{}/api/installation_overview",
                server.info.local_url
            ))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let matching: Vec<_> = overview["packages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|package| package["manifest"]["id"] == "example.builtin")
            .collect();
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0]["builtin"], true);
        assert_eq!(overview["jobs"], json!([]));
        assert_eq!(overview["resources"], json!([]));
        let deleted = client
            .post(format!("{}/api/delete_installer", server.info.local_url))
            .json(&json!({"request": {"digest": matching[0]["digest"]}}))
            .send()
            .await
            .unwrap();
        assert_eq!(deleted.status(), 400);
        server.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn imported_installers_can_be_reviewed_over_http_without_executing_scripts() {
    use base64::Engine;
    use std::io::Write;
    let home = tempfile::tempdir().unwrap();
    let target = home.path().join("extension");
    let manifest = json!({
        "protocol": 1, "id": "example.browser", "version": "1.0.0", "name": "Browser tools",
        "platforms": [format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)],
        "inputs": {"profile": {"label": "Browser profile", "kind": "directory"}},
        "outputs": [{"kind": "browser_extension", "browser": "chrome", "profile": "${input.profile}", "extensionId": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "key": "browser:example", "lifetime": "forever"}],
        "scripts": {"install": "install.sh", "verify": "verify.sh"}, "requires": ["dolores"]
    });
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in [
        ("manifest.yaml", serde_yaml::to_string(&manifest).unwrap()),
        (
            "install.sh",
            format!("dolores mkdir '{}'", target.display()),
        ),
        ("verify.sh", "dolores verify".into()),
    ] {
        archive
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(body.as_bytes()).unwrap();
    }
    let bytes = archive.finish().unwrap().into_inner();
    let mut server = Server::start(ServerOptions {
        data_home: Some(home.path().join("data")),
        ..Default::default()
    })
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let base = &server.info.local_url;
    let imported = client.post(format!("{base}/api/import_installer"))
        .json(&json!({"request": {"filename": "browser.zip", "data": base64::engine::general_purpose::STANDARD.encode(bytes)}}))
        .send().await.unwrap();
    assert_eq!(imported.status(), 200);
    let package: Value = imported.json().await.unwrap();
    let planned = client
        .post(format!("{base}/api/plan_installation"))
        .json(
            &json!({"request": {"digest": package["digest"], "inputs": {"profile": home.path()}}}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(planned.status(), 200);
    let plan: Value = planned.json().await.unwrap();
    assert_eq!(plan["outputs"][0]["kind"], "browser_extension");
    assert_eq!(plan["outputs"][0]["lifetime"], "forever");
    assert_eq!(
        plan["inputs"]["profile"],
        home.path().canonicalize().unwrap().to_str().unwrap()
    );
    assert!(
        !target.exists(),
        "Import and review must not run installer scripts"
    );
    let overview: Value = client
        .post(format!("{base}/api/installation_overview"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(overview["jobs"], json!([]));
    assert_eq!(overview["resources"], json!([]));
    assert_eq!(
        client
            .post(format!("{base}/api/delete_installer"))
            .json(&json!({"request": {"digest": package["digest"]}}))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn environment_api_persists_explicit_defaults_and_broadcasts_only_invalidations() {
    let home = tempfile::tempdir().unwrap();
    let installation = home.path().join("runtime/bin");
    std::fs::create_dir_all(&installation).unwrap();
    for (name, body) in [
        ("node", "#!/bin/sh\nprintf 'v99.0.0\\n'\n"),
        ("npm", "#!/bin/sh\nexec node --version\n"),
        ("npx", "#!/bin/sh\nexec node --version\n"),
    ] {
        let path = installation.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut server = Server::start(ServerOptions {
        data_home: Some(home.path().join("data")),
        ..Default::default()
    })
    .await
    .unwrap();
    let client = reqwest::Client::new();
    let base = server.info.local_url.clone();
    let ws = base.replacen("http:", "ws:", 1) + "/api/events";
    let (mut a, _) = tokio_tungstenite::connect_async(&ws).await.unwrap();
    let (mut b, _) = tokio_tungstenite::connect_async(&ws).await.unwrap();
    let initial: Value = client
        .post(format!("{base}/api/installation_overview"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial["resources"], json!([]));
    assert_eq!(initial["defaults"], json!({}));
    let response = client
        .post(format!("{base}/api/adopt_environment"))
        .json(&json!({"request": {"runtime":"node", "name": "Local Node", "path": installation.parent().unwrap()}}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let adopted: Value = response.json().await.unwrap();
    let resource_id = adopted["id"].as_str().unwrap();
    async fn changed(
        socket: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        resource_id: &str,
    ) -> Value {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while let Some(message) = socket.next().await {
                let tokio_tungstenite::tungstenite::Message::Text(text) = message.unwrap() else {
                    continue;
                };
                let event: Value = serde_json::from_str(&text).unwrap();
                if event["metadata"]["entityKind"] == "installation"
                    && event["metadata"]["entityId"] == resource_id
                {
                    return event;
                }
            }
            panic!("WebSocket closed before installation notification");
        })
        .await
        .unwrap()
    }
    let event_a = changed(&mut a, resource_id).await;
    let event_b = changed(&mut b, resource_id).await;
    assert_eq!(event_a["seq"], event_b["seq"]);
    assert!(event_a["metadata"].get("items").is_none());
    assert!(event_a["metadata"].get("path").is_none());
    assert!(event_a.get("payload").is_none());
    let saved: Value = client
        .post(format!("{base}/api/installation_overview"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["defaults"], json!({}));
    assert_eq!(saved["resources"][0]["version"], "v99.0.0");
    let id = saved["resources"][0]["id"].clone();
    let bad = client
        .post(format!("{base}/api/set_default_environment"))
        .json(&json!({"request": {"runtime":"node", "id": "unknown"}}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);
    let selected = client
        .post(format!("{base}/api/set_default_environment"))
        .json(&json!({"request": {"runtime":"node", "id": id}}))
        .send()
        .await
        .unwrap();
    assert_eq!(selected.status(), 204);
    let persisted: Value = client
        .post(format!("{base}/api/installation_overview"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(persisted["defaults"]["node"], id);
    assert!(!home.path().join("data/node-environments.json").exists());
    let removed = client
        .post(format!("{base}/api/delete_installed_resource"))
        .json(&json!({"request": {"id": id}}))
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), 204);
    let final_state: Value = client
        .post(format!("{base}/api/installation_overview"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(final_state["defaults"]["node"].is_null());
    assert_eq!(final_state["resources"], json!([]));
    assert!(installation.join("node").is_file());
    server.shutdown().await.unwrap();
}
