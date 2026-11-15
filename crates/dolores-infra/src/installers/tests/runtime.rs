use super::*;

#[tokio::test]
async fn brush_executes_bash_constructs_and_persists_typed_results_without_a_client() {
    let (directory, store) = context().await;
    let manager = manager(store.clone()).await;
    let result = InstallerResult {
        protocol: 1,
        resources: vec![resource("extension:brush", directory.path())],
    };
    let script = format!(
        "set -e\nvalues=(first second)\nfor value in \"${{values[@]}}\"; do echo \"$value\"; done\n[ \"$(printf '%s' brush)\" = brush ]\necho \"$((2 + 3))\"\ncd \"$DOLORES_JOB_DIR\"\ndolores mkdir nested\ndolores copy \"$DOLORES_PACKAGE_DIR/manifest.yaml\" nested/manifest.yaml\n[ -f nested/manifest.yaml ]\ndolores result {}\n",
        quote(&serde_json::to_string(&result).unwrap())
    );
    let package = manager
        .import(
            "brush.zip",
            package_bytes(
                &manifest("brush", "extension:brush"),
                &script,
                "dolores verify",
            ),
        )
        .await
        .unwrap();
    let plan = store
        .create_plan(&package.digest, Default::default())
        .await
        .unwrap();
    let a = manager.start(&plan.id).await.unwrap();
    let b = manager.start(&plan.id).await.unwrap();
    assert_eq!(a.id, b.id);
    let job = terminal(&manager, &a.id).await;
    assert_eq!(
        job.state,
        InstallState::Succeeded,
        "{}\n{}",
        job.message,
        job.log
    );
    assert!(job.log.contains("first\nsecond\n5"), "{}", job.log);
    let resources = store.resources().await.unwrap();
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].job_id.as_deref(), Some(a.id.as_str()));
    assert!(store.defaults().await.unwrap().is_empty());
    shutdown(&manager).await;
}

#[tokio::test]
async fn waiting_jobs_can_verify_after_the_installer_was_removed_without_reinstalling() {
    let (directory, store) = context().await;
    let manager = manager(store.clone()).await;
    let marker = directory.path().join("installed-once");
    let confirmed = directory.path().join("confirmed");
    let result = InstallerResult {
        protocol: 1,
        resources: vec![resource("extension:waiting", directory.path())],
    };
    let script = format!(
        "set -e\n[ ! -d {} ]\ndolores mkdir {}\ndolores result {}\ndolores wait 'Confirm extension installation in your browser'\n",
        quote(&marker.to_string_lossy()),
        quote(&marker.to_string_lossy()),
        quote(&serde_json::to_string(&result).unwrap())
    );
    let verify = format!(
        "if [ ! -f {} ]; then dolores wait 'Still waiting for browser confirmation'; exit 0; fi\ndolores verify\n",
        quote(&confirmed.to_string_lossy())
    );
    let package = manager
        .import(
            "waiting.zip",
            package_bytes(&manifest("waiting", "extension:waiting"), &script, &verify),
        )
        .await
        .unwrap();
    let plan = store
        .create_plan(&package.digest, Default::default())
        .await
        .unwrap();
    let job = manager.start(&plan.id).await.unwrap();
    let job = terminal(&manager, &job.id).await;
    assert_eq!(
        job.state,
        InstallState::WaitingForUser,
        "{}\n{}",
        job.message,
        job.log
    );
    assert!(store.resources().await.unwrap().is_empty());
    assert!(
        store
            .create_plan(&package.digest, Default::default())
            .await
            .is_err()
    );
    store.remove_package(&package.digest).await.unwrap();
    // Give the finished worker's task scope time to close before verification.
    tokio::time::sleep(Duration::from_millis(30)).await;
    manager.verify(&job.id).await.unwrap();
    assert_eq!(
        terminal(&manager, &job.id).await.state,
        InstallState::WaitingForUser
    );
    std::fs::write(confirmed, b"confirmed").unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    manager.verify(&job.id).await.unwrap();
    let job = terminal(&manager, &job.id).await;
    assert_eq!(
        job.state,
        InstallState::Succeeded,
        "{}\n{}",
        job.message,
        job.log
    );
    assert_eq!(store.resources().await.unwrap().len(), 1);
    shutdown(&manager).await;
}

#[tokio::test]
async fn exit_zero_is_insufficient_and_failures_keep_their_claims() {
    let (_directory, store) = context().await;
    let manager = manager(store.clone()).await;
    let package = manager
        .import(
            "empty.zip",
            package_bytes(
                &manifest("empty", "extension:empty"),
                "echo no-result\nexit 0",
                "exit 0",
            ),
        )
        .await
        .unwrap();
    let plan = store
        .create_plan(&package.digest, Default::default())
        .await
        .unwrap();
    let job = manager.start(&plan.id).await.unwrap();
    let job = terminal(&manager, &job.id).await;
    assert_eq!(job.state, InstallState::NeedsAttention);
    assert!(store.resources().await.unwrap().is_empty());
    assert!(
        store
            .create_plan(&package.digest, Default::default())
            .await
            .is_err()
    );
    store.abandon(&job.id).await.unwrap();
    assert!(
        store
            .create_plan(&package.digest, Default::default())
            .await
            .is_ok()
    );
    shutdown(&manager).await;
}

#[tokio::test]
async fn input_values_are_data_not_shell_source_and_logs_are_bounded() {
    let (directory, store) = context().await;
    let manager = manager(store.clone()).await;
    let literal = directory.path().join("literal \"; $(echo unexpected)");
    let mut manifest = manifest("inputs", "extension:${input.target}");
    manifest.inputs.insert(
        "target".into(),
        InstallerInput {
            label: "Target".into(),
            kind: InputKind::Directory,
            default: None,
            choices: vec![],
        },
    );
    let script = "set -e\ndolores mkdir \"$DOLORES_INPUT_TARGET\"\nprintf '%100000s' x\nexit 1\n";
    let package = manager
        .import("input.zip", package_bytes(&manifest, script, "exit 0"))
        .await
        .unwrap();
    let plan = store
        .create_plan(
            &package.digest,
            BTreeMap::from([("target".into(), literal.to_string_lossy().into_owned())]),
        )
        .await
        .unwrap();
    let job = manager.start(&plan.id).await.unwrap();
    let job = terminal(&manager, &job.id).await;
    assert_eq!(job.state, InstallState::NeedsAttention);
    assert!(literal.is_dir());
    assert!(job.log.len() <= 64 * 1024);
    shutdown(&manager).await;
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_a_queued_job_does_not_execute_its_script() {
    let (directory, store) = context().await;
    let manager = manager(store.clone()).await;
    let marker = directory.path().join("must-not-run");
    let script = format!("dolores mkdir {}", quote(&marker.to_string_lossy()));
    let package = manager
        .import(
            "queued.zip",
            package_bytes(&manifest("queued", "extension:queued"), &script, "exit 0"),
        )
        .await
        .unwrap();
    let plan = store
        .create_plan(&package.digest, Default::default())
        .await
        .unwrap();
    let job = manager.start(&plan.id).await.unwrap();
    manager.cancel(&job.id).await.unwrap();
    assert_eq!(
        terminal(&manager, &job.id).await.state,
        InstallState::Cancelled
    );
    assert!(!marker.exists());
    assert!(
        store
            .create_plan(&package.digest, Default::default())
            .await
            .is_err()
    );
    shutdown(&manager).await;
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_stops_background_descendants_and_retains_unverified_outputs() {
    let (directory, store) = context().await;
    let manager = manager(store.clone()).await;
    let pid_file = directory.path().join("child.pid");
    let mut manifest = manifest("cancel", "extension:cancel");
    manifest.requires = vec!["sh".into(), "sleep".into()];
    let script = format!(
        "sh -c 'sleep 60 & printf \"%s\\n\" \"$!\" > \"$1\"; wait' installer-test {}\n",
        quote(&pid_file.to_string_lossy())
    );
    let package = manager
        .import("cancel.zip", package_bytes(&manifest, &script, "exit 0"))
        .await
        .unwrap();
    let plan = store
        .create_plan(&package.digest, Default::default())
        .await
        .unwrap();
    let job = manager.start(&plan.id).await.unwrap();
    let pid: i32 = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(contents) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = contents.trim().parse()
            {
                break pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    manager.cancel(&job.id).await.unwrap();
    assert_eq!(
        terminal(&manager, &job.id).await.state,
        InstallState::Cancelled
    );
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        assert!(
            stat.split(')')
                .nth(1)
                .unwrap()
                .trim_start()
                .starts_with('Z'),
            "Background process survived cancellation: {stat}"
        );
    }
    #[cfg(not(target_os = "linux"))]
    assert_ne!(unsafe { libc::kill(pid, 0) }, 0);
    assert!(
        store
            .create_plan(&package.digest, Default::default())
            .await
            .is_err()
    );
    shutdown(&manager).await;
}

#[cfg(target_os = "linux")]
#[test]
fn crashing_host_entry() {
    let Some(root) = std::env::var_os("DOLORES_TEST_CRASH_ROOT") else {
        return;
    };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let root = std::path::PathBuf::from(root);
        let home = crate::storage::DataHome::open(root.join("data"))
            .await
            .unwrap();
        let store =
            InstallationStore::new(home.db_pool().clone(), home.root().into(), root.join("app"));
        let manager = manager(store.clone()).await;
        let mut manifest = manifest("host-crash", "extension:host-crash");
        manifest.requires = vec!["sh".into(), "sleep".into()];
        let script = format!(
            "sh -c 'sleep 60 & printf \"%s\\n\" \"$!\" > \"$1\"; wait' installer-test {}\n",
            quote(&root.join("descendant.pid").to_string_lossy())
        );
        let package = manager
            .import("crash.zip", package_bytes(&manifest, &script, "exit 0"))
            .await
            .unwrap();
        let plan = store
            .create_plan(&package.digest, Default::default())
            .await
            .unwrap();
        let job = manager.start(&plan.id).await.unwrap();
        std::fs::write(root.join("job.id"), job.id).unwrap();
        std::future::pending::<()>().await;
    });
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn host_crash_stops_descendants_before_recovery_and_retains_claims() {
    let (directory, store) = context().await;
    let mut host = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "installers::tests::runtime::crashing_host_entry",
            "--nocapture",
        ])
        .env("DOLORES_TEST_CRASH_ROOT", directory.path())
        .kill_on_drop(true)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .unwrap();
    let (id, descendant): (String, i32) = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let (Ok(id), Ok(pid)) = (
                std::fs::read_to_string(directory.path().join("job.id")),
                std::fs::read_to_string(directory.path().join("descendant.pid")),
            ) && let Ok(pid) = pid.trim().parse()
            {
                break (id, pid);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Crash fixture did not start its descendant");
    host.kill().await.unwrap();
    let recovered = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (refresh, _) = tokio::sync::watch::channel(());
            if let Ok(manager) = InstallationManager::with_worker(
                store.clone(),
                refresh,
                std::env::current_exe().unwrap(),
                vec![
                    "--exact".into(),
                    "installers::tests::worker_entry".into(),
                    "--nocapture".into(),
                ],
            )
            .await
            {
                break manager;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("Crashed worker retained the host lease");
    let job = recovered.store().job(&id).await.unwrap();
    assert_eq!(job.state, InstallState::NeedsAttention);
    assert!(
        recovered
            .store()
            .create_plan(&job.plan.package.digest, Default::default())
            .await
            .is_err()
    );
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{descendant}/stat")) {
        assert!(
            stat.split(')')
                .nth(1)
                .unwrap()
                .trim_start()
                .starts_with('Z'),
            "Descendant survived its host: {stat}"
        );
    }
    assert!(recovered.store().resources().await.unwrap().is_empty());
    shutdown(&recovered).await;
}
