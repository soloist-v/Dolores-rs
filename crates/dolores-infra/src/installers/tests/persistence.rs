use super::*;

#[tokio::test]
async fn concurrent_hosts_claim_one_identity_even_with_different_keys_before_scripts_run() {
    let (_directory, store) = context().await;
    let first = install_plan(&store, "first", "extension:shared").await;
    let second = install_plan(&store, "second", "another-installer-key").await;
    let pool =
        crate::database::crud::open_sqlite_pool(&store.root.parent().unwrap().join("data.db"))
            .await
            .unwrap();
    let other = InstallationStore::new(
        pool,
        store.root.parent().unwrap().into(),
        store.paths.exe_dir.clone(),
    );
    let (a, b) = tokio::join!(store.claim(&first.id), other.claim(&second.id));
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(store.jobs().await.unwrap().len(), 1);
    let claimed = a.or(b).unwrap().0;
    let (retry, created) = store.claim(&claimed.plan.id).await.unwrap();
    assert!(!created);
    assert_eq!(retry.id, claimed.id);
}

#[tokio::test]
async fn result_commit_is_all_or_nothing_and_requires_the_reserved_output_set() {
    let (directory, store) = context().await;
    let mut manifest = manifest("atomic", "extension:first");
    manifest.outputs.push(OutputDeclaration {
        target: ResourceTarget::BrowserExtension {
            browser: "chrome".into(),
            profile: "${exe_dir}/second".into(),
            extension_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        },
        key: "extension:second".into(),
        lifetime: KeyLifetime::Registered,
    });
    let package = InstallerPackage {
        digest: "atomic".into(),
        manifest,
        builtin: false,
    };
    store.register_package(&package).await.unwrap();
    let plan = store
        .create_plan("atomic", Default::default())
        .await
        .unwrap();
    let (job, _) = store.claim(&plan.id).await.unwrap();
    store
        .change_job(&job.id, |job| {
            job.state = InstallState::Running;
            Ok(())
        })
        .await
        .unwrap();
    let first = resource("extension:first", directory.path());
    let mut second = resource("extension:second", directory.path());
    if let ResourceData::BrowserExtension { profile, .. } = &mut second.data {
        *profile = store
            .paths
            .exe_dir
            .join("second")
            .to_string_lossy()
            .into_owned();
    }
    sqlx::raw_sql("CREATE TRIGGER fail_second BEFORE INSERT ON installed_resources WHEN NEW.resource_key = 'extension:second' BEGIN SELECT RAISE(ABORT, 'simulated storage failure'); END;").execute(&store.pool).await.unwrap();
    let invalid = InstallerResult {
        protocol: 1,
        resources: vec![first.clone(), second],
    };
    assert!(store.finish(&job.id, invalid).await.is_err());
    assert!(store.resources().await.unwrap().is_empty());
    assert_eq!(
        store.job(&job.id).await.unwrap().state,
        InstallState::Running
    );
    for resources in [
        vec![],
        vec![first],
        vec![resource("unreserved", directory.path())],
    ] {
        assert!(
            store
                .finish(
                    &job.id,
                    InstallerResult {
                        protocol: 1,
                        resources
                    }
                )
                .await
                .is_err()
        );
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM resource_claims")
            .fetch_one(&store.pool)
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn successful_result_and_notification_are_durable_and_once_only_keys_survive_removal() {
    let (directory, store) = context().await;
    let mut package = InstallerPackage {
        digest: "once".into(),
        manifest: manifest("once", "extension:once"),
        builtin: false,
    };
    package.manifest.outputs[0].lifetime = KeyLifetime::Forever;
    store.register_package(&package).await.unwrap();
    let plan = store.create_plan("once", Default::default()).await.unwrap();
    let (job, _) = store.claim(&plan.id).await.unwrap();
    store
        .change_job(&job.id, |job| {
            job.state = InstallState::Running;
            Ok(())
        })
        .await
        .unwrap();
    store
        .finish(
            &job.id,
            InstallerResult {
                protocol: 1,
                resources: vec![resource("extension:once", directory.path())],
            },
        )
        .await
        .unwrap();
    let saved = store.resources().await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(
        store.job(&job.id).await.unwrap().state,
        InstallState::Succeeded
    );
    assert!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM installation_outbox")
            .fetch_one(&store.pool)
            .await
            .unwrap()
            > 0
    );
    store.remove_resource(&saved[0].id).await.unwrap();
    assert!(store.resources().await.unwrap().is_empty());
    assert!(store.create_plan("once", Default::default()).await.is_err());
    assert!(store.abandon(&job.id).await.is_err());
}

#[tokio::test]
async fn recovery_does_not_repeat_external_effects_or_release_unknown_claims() {
    let (_directory, store) = context().await;
    let plan = install_plan(&store, "recovery", "extension:recovery").await;
    let (job, _) = store.claim(&plan.id).await.unwrap();
    store
        .change_job(&job.id, |job| {
            job.state = InstallState::Running;
            Ok(())
        })
        .await
        .unwrap();
    store.recover().await.unwrap();
    assert_eq!(
        store.job(&job.id).await.unwrap().state,
        InstallState::NeedsAttention
    );
    assert!(
        store
            .create_plan("recovery", Default::default())
            .await
            .is_err()
    );
    store.abandon(&job.id).await.unwrap();
    assert!(
        store
            .create_plan("recovery", Default::default())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn result_type_must_match_and_expired_plans_never_reserve_outputs() {
    let (_directory, store) = context().await;
    let mut plan = install_plan(&store, "expired", "extension:expired").await;
    plan.expires_at = 0;
    sqlx::query("UPDATE install_plans SET body=? WHERE id=?")
        .bind(serde_json::to_string(&plan).unwrap())
        .bind(&plan.id)
        .execute(&store.pool)
        .await
        .unwrap();
    assert!(store.claim(&plan.id).await.is_err());
    assert!(store.jobs().await.unwrap().is_empty());
    let wrong = ResourceSpec {
        key: "extension:expired".into(),
        name: "Wrong type".into(),
        data: ResourceData::Environment {
            runtime: RuntimeKind::Node,
            root: "/tmp".into(),
            version: "1".into(),
            commands: Default::default(),
            env: Default::default(),
        },
    };
    assert!(
        store::validate_result(
            &plan,
            &InstallerResult {
                protocol: 1,
                resources: vec![wrong]
            },
            &store.paths
        )
        .is_err()
    );
}
