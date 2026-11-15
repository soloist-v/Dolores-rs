use super::*;
use std::{collections::BTreeMap, io::Write, path::Path, time::Duration};

mod builtin;
#[cfg(unix)]
mod environments;
mod packages;
mod persistence;
mod runtime;

#[test]
fn worker_entry() {
    let Some(path) = std::env::var_os("DOLORES_INSTALLER_REQUEST") else {
        return;
    };
    let _lease = process::prepare_worker().unwrap();
    let request = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(worker::run(request))
        .unwrap();
}

async fn context() -> (tempfile::TempDir, InstallationStore) {
    let directory = tempfile::tempdir().unwrap();
    let exe = directory.path().join("app");
    std::fs::create_dir(&exe).unwrap();
    let home = crate::storage::DataHome::open(directory.path().join("data"))
        .await
        .unwrap();
    let store = InstallationStore::new(home.db_pool().clone(), home.root().to_owned(), exe);
    (directory, store)
}

async fn manager(store: InstallationStore) -> InstallationManager {
    let (refresh, _) = tokio::sync::watch::channel(());
    InstallationManager::with_worker(
        store,
        refresh,
        std::env::current_exe().unwrap(),
        vec![
            "--exact".into(),
            "installers::tests::worker_entry".into(),
            "--nocapture".into(),
        ],
    )
    .await
    .unwrap()
}

fn manifest(id: &str, key: &str) -> InstallerManifest {
    InstallerManifest {
        protocol: 1,
        id: id.into(),
        version: "1.0.0".into(),
        name: "Test installer".into(),
        description: String::new(),
        icon: None,
        platforms: vec![package::platform()],
        inputs: Default::default(),
        outputs: vec![OutputDeclaration {
            target: ResourceTarget::BrowserExtension {
                browser: "chrome".into(),
                profile: "${exe_dir}".into(),
                extension_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            },
            key: key.into(),
            lifetime: KeyLifetime::Registered,
        }],
        scripts: InstallerScripts {
            install: "install.sh".into(),
            verify: "verify.sh".into(),
        },
        resources: vec![],
        requires: vec![],
    }
}

fn zip_files(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes, mode) in files {
        zip.start_file(
            *name,
            zip::write::SimpleFileOptions::default().unix_permissions(*mode),
        )
        .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn package_bytes(manifest: &InstallerManifest, install: &str, verify: &str) -> Vec<u8> {
    zip_files(&[
        (
            "manifest.yaml",
            serde_yaml::to_string(manifest).unwrap().as_bytes(),
            0o600,
        ),
        ("install.sh", install.as_bytes(), 0o600),
        ("verify.sh", verify.as_bytes(), 0o600),
    ])
}

fn resource(key: &str, path: &Path) -> ResourceSpec {
    ResourceSpec {
        key: key.into(),
        name: "Test extension".into(),
        data: ResourceData::BrowserExtension {
            browser: "chrome".into(),
            profile: path.join("app").to_string_lossy().into_owned(),
            extension_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            version: "1.0.0".into(),
            installation_method: "test-registration".into(),
            location: path.to_string_lossy().into_owned(),
        },
    }
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

async fn install_plan(store: &InstallationStore, id: &str, key: &str) -> InstallPlan {
    let package = InstallerPackage {
        digest: id.into(),
        manifest: manifest(id, key),
        builtin: false,
    };
    store.register_package(&package).await.unwrap();
    store.create_plan(id, BTreeMap::new()).await.unwrap()
}

async fn terminal(manager: &InstallationManager, id: &str) -> InstallJob {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let job = manager.store().job(id).await.unwrap();
            if !job.state.active() {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Worker did not finish")
}

async fn shutdown(manager: &InstallationManager) {
    manager
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
}
