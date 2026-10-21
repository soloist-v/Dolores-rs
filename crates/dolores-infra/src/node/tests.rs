#![cfg(unix)]

use super::*;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn installation(root: &Path, version: &str) -> PathBuf {
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (name, body) in [
        ("node", format!("#!/bin/sh\nprintf '{version}\\n'\n")),
        ("npm", "#!/bin/sh\nexec node --version\n".to_string()),
        ("npx", "#!/bin/sh\nexec node --version\n".to_string()),
    ] {
        let path = bin.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

#[tokio::test]
async fn default_is_always_explicit_and_never_falls_back_to_system_path() {
    let temp = tempfile::tempdir().unwrap();
    let store = NodeEnvironmentStore::new(temp.path().join("data"), temp.path().to_path_buf());
    assert!(store.load().unwrap().items.is_empty());
    assert!(store.load().unwrap().default_id.is_none());
    let resolve = |program: &str| {
        resolve_node_environment(store.clone(), PathBuf::from(program), BTreeMap::new())
    };
    assert!(
        resolve("npx")
            .await
            .unwrap_err()
            .to_string()
            .contains("Select a default")
    );
    assert!(resolve("/explicit/node/npx").await.is_err());
    assert_eq!(resolve("python").await.unwrap().0, PathBuf::from("python"));
    let bin = installation(&temp.path().join("runtime"), "v99.1.0");
    let item = store
        .save_existing(None, "Local", bin.to_str().unwrap())
        .unwrap();
    assert!(store.load().unwrap().default_id.is_none());
    assert!(resolve("node").await.is_err());
    store.set_default(&item.id).unwrap();
    assert_eq!(resolve("node").await.unwrap().0, bin.join("node"));
    assert_eq!(
        resolve("/explicit/node/npx").await.unwrap().0,
        bin.join("npx")
    );
    std::fs::remove_file(bin.join("node")).unwrap();
    assert!(
        resolve("npx")
            .await
            .unwrap_err()
            .to_string()
            .contains("unavailable")
    );
}

#[tokio::test]
async fn changing_default_selects_the_same_node_for_npx_and_child_processes() {
    let temp = tempfile::tempdir().unwrap();
    let store = NodeEnvironmentStore::new(temp.path().join("data"), temp.path().to_path_buf());
    for (name, version) in [("First", "v98.0.0"), ("Second", "v99.0.0")] {
        let bin = installation(&temp.path().join(name), version);
        let item = store
            .save_existing(None, name, bin.to_str().unwrap())
            .unwrap();
        store.set_default(&item.id).unwrap();
        let env = BTreeMap::from([("PATH".to_string(), "/custom/path".to_string())]);
        let (program, env) = resolve_node_environment(store.clone(), "npx".into(), env)
            .await
            .unwrap();
        assert_eq!(program, bin.join("npx"));
        assert_eq!(std::env::split_paths(&env["PATH"]).next().unwrap(), bin);
        assert!(env["PATH"].ends_with(":/custom/path"));
        let output = std::process::Command::new(program)
            .arg("--version")
            .envs(env)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), version);
    }
}

#[test]
fn registrations_survive_relocation_and_removal_never_deletes_installations() {
    let temp = tempfile::tempdir().unwrap();
    let exe = temp.path().join("old-app");
    let store = NodeEnvironmentStore::new(exe.join("data"), exe.clone());
    let bin = installation(&exe.join("runtimes/local"), "v99.0.0");
    let item = store
        .save_existing(None, "Portable", bin.to_str().unwrap())
        .unwrap();
    assert_eq!(item.path, "${exe_dir}/runtimes/local/bin");
    store.set_default(&item.id).unwrap();
    assert!(
        store
            .save_existing(
                None,
                "Duplicate",
                exe.join("runtimes/local").to_str().unwrap()
            )
            .is_err()
    );
    let external = installation(&temp.path().join("external"), "v98.0.0");
    let other = store
        .save_existing(None, "External", external.to_str().unwrap())
        .unwrap();
    assert_eq!(other.path, external.to_string_lossy());
    assert!(
        store
            .save_existing(None, "portable", external.to_str().unwrap())
            .is_err()
    );
    assert!(store.set_default("unknown").is_err());
    let relocated = temp.path().join("new-app");
    std::fs::rename(&exe, &relocated).unwrap();
    let store = NodeEnvironmentStore::new(relocated.join("data"), relocated.clone());
    assert!(fnm::inspect_node_runtime(store.resolve_path(&item.path)).is_ok());
    store.remove(&item.id).unwrap();
    let settings = store.load().unwrap();
    assert!(settings.default_id.is_none());
    assert_eq!(settings.items[0].id, other.id);
    assert!(relocated.join("runtimes/local/bin/node").is_file());
}

#[test]
fn concurrent_registrations_are_not_lost() {
    let temp = tempfile::tempdir().unwrap();
    let store = NodeEnvironmentStore::new(temp.path().join("data"), temp.path().to_path_buf());
    // Finish writing fixtures before any thread starts executing them.
    let bins = (0..6)
        .map(|index| installation(&temp.path().join(format!("runtime-{index}")), "v99.0.0"))
        .collect::<Vec<_>>();
    std::thread::scope(|scope| {
        for (index, bin) in bins.into_iter().enumerate() {
            let store = &store;
            scope.spawn(move || {
                store
                    .save_existing(None, &format!("Node {index}"), bin.to_str().unwrap())
                    .unwrap()
            });
        }
    });
    assert_eq!(store.load().unwrap().items.len(), 6);
    assert!(store.load().unwrap().default_id.is_none());
}
