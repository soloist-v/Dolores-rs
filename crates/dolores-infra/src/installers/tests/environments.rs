use super::*;
use std::os::unix::fs::PermissionsExt;

fn environment(root: &Path, runtime: RuntimeKind) {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let commands: &[&str] = match runtime {
        RuntimeKind::Node => &["node", "npm", "npx"],
        RuntimeKind::Python => &["python3", "pip3"],
        RuntimeKind::Uv => &["uv", "uvx"],
        RuntimeKind::PowerShell => &["pwsh"],
        RuntimeKind::Lua => &["lua"],
    };
    for name in commands {
        let path = bin.join(name);
        std::fs::write(&path, "#!/bin/sh\nprintf '99.0.0\\n'\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test]
async fn defaults_are_explicit_portable_and_consumed_by_command_capability() {
    let (_directory, store) = context().await;
    let data = store.root.parent().unwrap().to_owned();
    let exe = store.paths.exe_dir.clone();
    for (runtime, command) in [
        (RuntimeKind::Node, "npx"),
        (RuntimeKind::Python, "python"),
        (RuntimeKind::Uv, "uvx"),
        (RuntimeKind::PowerShell, "pwsh"),
        (RuntimeKind::Lua, "lua"),
    ] {
        assert!(
            resolve_environment(
                &store.pool,
                data.clone(),
                exe.clone(),
                command.into(),
                BTreeMap::new()
            )
            .await
            .is_err()
        );
        let root = exe.join("bin").join(runtime.as_str());
        environment(&root, runtime);
        let resource = adopt_environment(
            &store,
            runtime,
            runtime.as_str(),
            &root.join("bin").to_string_lossy(),
        )
        .await
        .unwrap();
        if let ResourceData::Environment { root, .. } = &resource.spec.data {
            assert!(root.starts_with("${exe_dir}/bin/"));
        } else {
            panic!("Wrong kind")
        }
        assert!(
            store
                .defaults()
                .await
                .unwrap()
                .get(runtime.as_str())
                .is_none()
        );
        store.set_default(runtime, &resource.id).await.unwrap();
        let (program, env) = resolve_environment(
            &store.pool,
            data.clone(),
            exe.clone(),
            command.into(),
            BTreeMap::from([
                ("CUSTOM".into(), "kept".into()),
                ("Path".into(), "another variable".into()),
            ]),
        )
        .await
        .unwrap();
        assert!(program.starts_with(&root));
        assert!(program.is_file());
        assert_eq!(env["CUSTOM"], "kept");
        assert_eq!(env["Path"], "another variable");
        assert!(
            std::env::split_paths(env.get("PATH").unwrap()).any(|path| path == root.join("bin"))
        );
        if runtime == RuntimeKind::Node {
            for command in ["npx.exe", "npx.cmd", "npx.bat"] {
                let (alias, _) = resolve_environment(
                    &store.pool,
                    data.clone(),
                    exe.clone(),
                    command.into(),
                    Default::default(),
                )
                .await
                .unwrap();
                assert_eq!(alias, root.join("bin/npx"));
            }
        }
        assert!(
            adopt_environment(&store, runtime, "Duplicate", &root.to_string_lossy())
                .await
                .is_err()
        );
        store.remove_resource(&resource.id).await.unwrap();
        assert!(
            !store
                .defaults()
                .await
                .unwrap()
                .contains_key(runtime.as_str())
        );
        assert!(root.join("bin").is_dir());
    }
}

#[tokio::test]
async fn existing_symlinks_cannot_bypass_directory_identity_claims() {
    let (directory, store) = context().await;
    let root = directory.path().join("node");
    environment(&root, RuntimeKind::Node);
    let alias = directory.path().join("alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    assert_eq!(
        store.paths.identity(&root.to_string_lossy()).unwrap(),
        store.paths.identity(&alias.to_string_lossy()).unwrap()
    );
    adopt_environment(&store, RuntimeKind::Node, "First", &root.to_string_lossy())
        .await
        .unwrap();
    assert!(
        adopt_environment(&store, RuntimeKind::Node, "Alias", &alias.to_string_lossy())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn legacy_json_is_imported_once_and_no_longer_written_or_used_for_defaults() {
    let (directory, store) = context().await;
    let root = directory.path().join("legacy-node");
    environment(&root, RuntimeKind::Node);
    let path = store.root.parent().unwrap().join("node-environments.json");
    let original = serde_json::to_vec(&serde_json::json!({"defaultId":"old-id", "items":[{"id":"old-id", "name":"Previous Node", "path":root.join("bin"), "version":"99.0.0"}]})).unwrap();
    std::fs::write(&path, &original).unwrap();
    store.migrate_node_file().await.unwrap();
    let resources = store.resources().await.unwrap();
    assert_eq!(resources.len(), 1);
    assert_eq!(store.defaults().await.unwrap()["node"], resources[0].id);
    store.remove_resource(&resources[0].id).await.unwrap();
    store.migrate_node_file().await.unwrap();
    assert!(store.resources().await.unwrap().is_empty());
    assert!(store.defaults().await.unwrap().is_empty());
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[tokio::test]
async fn moving_the_application_preserves_relative_environment_paths() {
    let (directory, store) = context().await;
    let root = store.paths.exe_dir.join("bin/node");
    environment(&root, RuntimeKind::Node);
    let resource = adopt_environment(
        &store,
        RuntimeKind::Node,
        "Portable",
        &root.to_string_lossy(),
    )
    .await
    .unwrap();
    store
        .set_default(RuntimeKind::Node, &resource.id)
        .await
        .unwrap();
    let moved = directory.path().join("moved");
    std::fs::rename(&store.paths.exe_dir, &moved).unwrap();
    let (program, _) = resolve_environment(
        &store.pool,
        store.root.parent().unwrap().into(),
        moved.clone(),
        "npx".into(),
        Default::default(),
    )
    .await
    .unwrap();
    assert_eq!(program, moved.join("bin/node/bin/npx"));
    let relocated = InstallationStore::new(
        store.pool.clone(),
        store.root.parent().unwrap().into(),
        moved.clone(),
    );
    assert!(
        adopt_environment(
            &relocated,
            RuntimeKind::Node,
            "Duplicate after relocation",
            &moved.join("bin/node").to_string_lossy()
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn managed_uv_paths_are_persisted_portably_and_expanded_for_all_consumers() {
    let (_directory, store) = context().await;
    let root = store.paths.exe_dir.join("bin/uv-managed");
    environment(&root, RuntimeKind::Uv);
    std::fs::create_dir(root.join("python")).unwrap();
    let resource = adopt_environment(
        &store,
        RuntimeKind::Uv,
        "Managed uv",
        &root.to_string_lossy(),
    )
    .await
    .unwrap();
    if let ResourceData::Environment { env, .. } = &resource.spec.data {
        assert_eq!(
            env["UV_PYTHON_INSTALL_DIR"],
            "${exe_dir}/bin/uv-managed/python"
        );
    } else {
        panic!("Not an environment");
    }
    store
        .set_default(RuntimeKind::Uv, &resource.id)
        .await
        .unwrap();
    let (_, env) = store
        .resolve_command("uv".into(), Default::default())
        .await
        .unwrap();
    assert_eq!(
        env["UV_PYTHON_INSTALL_DIR"],
        root.join("python").to_string_lossy()
    );
    assert_eq!(env["UV_CACHE_DIR"], root.join("cache").to_string_lossy());
    assert_eq!(env["UV_PYTHON_INSTALL_BIN"], "0");
}
