use super::*;

#[tokio::test]
async fn import_is_declarative_and_rejects_replacing_a_published_version() {
    let (directory, store) = context().await;
    let manager = manager(store).await;
    let marker = directory.path().join("not-executed");
    let manifest = manifest("declarative", "extension:declarative");
    let install = format!("dolores mkdir {}", quote(&marker.to_string_lossy()));
    let bytes = package_bytes(&manifest, &install, "exit 0");
    let package = manager.import("test.zip", bytes.clone()).await.unwrap();
    assert!(!marker.exists());
    assert_eq!(
        manager
            .import("same.zip", bytes.clone())
            .await
            .unwrap()
            .digest,
        package.digest
    );
    assert!(
        manager
            .import(
                "changed.zip",
                package_bytes(&manifest, "echo changed", "exit 0")
            )
            .await
            .is_err()
    );
    assert!(
        manager
            .store()
            .create_plan(
                &package.digest,
                BTreeMap::from([("unknown".into(), "value".into())])
            )
            .await
            .is_err()
    );
    manager
        .store()
        .remove_package(&package.digest)
        .await
        .unwrap();
    assert!(
        manager
            .import(
                "changed.zip",
                package_bytes(&manifest, "echo changed", "exit 0")
            )
            .await
            .is_err()
    );
    assert_eq!(
        manager.import("original.zip", bytes).await.unwrap().digest,
        package.digest
    );
    shutdown(&manager).await;
}

#[test]
fn archives_reject_traversal_links_and_duplicates() {
    let root = tempfile::tempdir().unwrap();
    for name in [
        "../escape",
        "/absolute",
        "C:/escape",
        "directory/../../escape",
        "directory\\..\\escape",
    ] {
        let bytes = zip_files(&[(name, b"unsafe", 0o600)]);
        let source = root.path().join("source.zip");
        std::fs::write(&source, bytes).unwrap();
        let target = tempfile::tempdir().unwrap();
        assert!(archive::extract(&source, target.path()).is_err(), "{name}");
    }
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_size(0);
    header.set_mode(0o777);
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_link_name("/tmp").unwrap();
    header.set_cksum();
    tar.append_data(&mut header, "link", &b""[..]).unwrap();
    let bytes = tar.into_inner().unwrap().finish().unwrap();
    let source = root.path().join("link.tar.gz");
    std::fs::write(&source, bytes).unwrap();
    assert!(archive::extract(&source, root.path()).is_err());
    let duplicate = zip_files(&[("Case", b"a", 0o600), ("case", b"b", 0o600)]);
    std::fs::write(&source, duplicate).unwrap();
    assert!(archive::extract(&source, root.path()).is_err());
}

#[tokio::test]
async fn imports_tar_gz_packages_with_the_same_protocol() {
    let (_directory, store) = context().await;
    let manager = manager(store).await;
    let yaml = serde_yaml::to_string(&manifest("gzip", "extension:gzip")).unwrap();
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for (name, content) in [
        ("manifest.yaml", yaml.as_str()),
        ("install.sh", "exit 0"),
        ("verify.sh", "exit 0"),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o600);
        header.set_cksum();
        tar.append_data(&mut header, name, content.as_bytes())
            .unwrap();
    }
    let bytes = tar.into_inner().unwrap().finish().unwrap();
    let package = manager.import("test.tar.gz", bytes).await.unwrap();
    assert_eq!(package.manifest.id, "gzip");
    shutdown(&manager).await;
}

#[tokio::test]
async fn package_integrity_is_checked_before_execution_and_host_ownership_is_exclusive() {
    let (_directory, store) = context().await;
    let manager = manager(store.clone()).await;
    let (refresh, _) = tokio::sync::watch::channel(());
    assert!(
        InstallationManager::new(store.clone(), refresh)
            .await
            .is_err()
    );
    let package = manager
        .import(
            "test.zip",
            package_bytes(
                &manifest("integrity", "extension:integrity"),
                "echo safe",
                "exit 0",
            ),
        )
        .await
        .unwrap();
    std::fs::write(
        store
            .root
            .join("packages")
            .join(&package.digest)
            .join("install.sh"),
        "echo modified",
    )
    .unwrap();
    let plan = store
        .create_plan(&package.digest, Default::default())
        .await
        .unwrap();
    let job = manager.start(&plan.id).await.unwrap();
    let job = terminal(&manager, &job.id).await;
    assert_eq!(job.state, InstallState::NeedsAttention);
    assert!(job.log.contains("modified"), "{}", job.log);
    assert!(store.resources().await.unwrap().is_empty());
    shutdown(&manager).await;
}
