use super::*;
use std::borrow::Cow;

#[tokio::test]
async fn withdrawn_builtins_leave_imported_packages_and_pinned_plans_intact() {
    let (_directory, store) = context().await;
    let host = manager(store.clone()).await;
    let manifest = manifest("retired.browser", "extension:retired");
    let builtin = host
        .register_builtin(
            &manifest.id,
            Cow::Owned(package_bytes(&manifest, "exit 0", "exit 0")),
        )
        .await
        .unwrap();
    let plan = store
        .create_plan(&builtin.digest, BTreeMap::new())
        .await
        .unwrap();
    let custom = host
        .import(
            "custom.zip",
            package_bytes(
                &super::manifest("custom.browser", "extension:custom"),
                "exit 0",
                "exit 0",
            ),
        )
        .await
        .unwrap();
    host.register_builtins(&[]).await.unwrap();
    let packages = store.packages().await.unwrap();
    assert!(
        !packages
            .iter()
            .any(|package| package.digest == builtin.digest)
    );
    assert!(
        packages
            .iter()
            .any(|package| package.digest == custom.digest)
    );
    assert!(
        packages
            .iter()
            .all(|package| package.manifest.id != "dolores.fnm-node")
    );
    assert!(
        store
            .root
            .join("packages")
            .join(&builtin.digest)
            .join("install.sh")
            .is_file()
    );
    let (job, _) = store.claim(&plan.id).await.unwrap();
    assert_eq!(job.plan.package.digest, builtin.digest);
    shutdown(&host).await;
}

#[tokio::test]
async fn builtins_promote_imports_cache_restarts_and_preserve_pinned_jobs_on_upgrade() {
    let (_directory, store) = context().await;
    let host = manager(store.clone()).await;
    let mut manifest = manifest("example.builtin", "builtin:example");
    let original = package_bytes(&manifest, "echo original", "exit 0");
    let imported = host.import("example.zip", original.clone()).await.unwrap();
    let plan = store
        .create_plan(&imported.digest, BTreeMap::new())
        .await
        .unwrap();
    let builtin = host
        .register_builtin(&manifest.id, Cow::Owned(original.clone()))
        .await
        .unwrap();
    assert!(builtin.builtin);
    assert_eq!(builtin.digest, imported.digest);
    assert!(store.remove_package(&builtin.digest).await.is_err());

    // An unchanged archive must reuse the cache without extracting any files.
    std::fs::rename(
        store.root.join("staging"),
        store.root.join("staging-paused"),
    )
    .unwrap();
    host.register_builtin(&manifest.id, Cow::Owned(original))
        .await
        .unwrap();
    std::fs::rename(
        store.root.join("staging-paused"),
        store.root.join("staging"),
    )
    .unwrap();

    manifest.version = "1.0.1".into();
    let updated = package_bytes(&manifest, "echo updated", "exit 0");
    let current = host
        .register_builtin(&manifest.id, Cow::Owned(updated.clone()))
        .await
        .unwrap();
    assert_ne!(current.digest, builtin.digest);
    let packages = store.packages().await.unwrap();
    let matching: Vec<_> = packages
        .iter()
        .filter(|package| package.manifest.id == manifest.id)
        .collect();
    assert_eq!(matching.len(), 1);
    assert_eq!(matching[0].digest, current.digest);
    assert!(
        store
            .root
            .join("packages")
            .join(&builtin.digest)
            .join("install.sh")
            .is_file()
    );
    let (job, _) = store.claim(&plan.id).await.unwrap();
    assert_eq!(job.plan.package.digest, builtin.digest);
    assert_eq!(job.plan.package.manifest.version, "1.0.0");
    shutdown(&host).await;
    drop(host);

    let restarted = manager(store.clone()).await;
    restarted
        .register_builtin(&manifest.id, Cow::Owned(updated))
        .await
        .unwrap();
    assert_eq!(
        store
            .packages()
            .await
            .unwrap()
            .iter()
            .filter(|package| package.manifest.id == manifest.id)
            .count(),
        1
    );
    shutdown(&restarted).await;
}

#[tokio::test]
async fn bundled_identity_must_match_before_publishing_the_package() {
    let (_directory, store) = context().await;
    let host = manager(store.clone()).await;
    let before = store.packages().await.unwrap().len();
    let bytes = package_bytes(
        &manifest("actual.id", "extension:actual"),
        "exit 0",
        "exit 0",
    );
    assert!(
        host.register_builtin("expected.id", Cow::Owned(bytes))
            .await
            .is_err()
    );
    assert_eq!(store.packages().await.unwrap().len(), before);
    shutdown(&host).await;
}
