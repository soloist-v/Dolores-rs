use super::*;

#[tokio::test]
async fn session_writer_is_exclusive_and_released_when_owner_exits() {
    let f = fixture().await;
    assert!(matches!(
        f.store.session_writer(f.session.id),
        Err(CommitError::Conflict(_))
    ));
    let Fixture {
        store,
        writer,
        session,
        temp,
    } = f;
    drop(writer);
    let replacement = store.session_writer(session.id).unwrap();
    close(Fixture {
        store,
        writer: replacement,
        session,
        temp,
    })
    .await;
}

#[tokio::test]
async fn data_space_has_one_execution_owner_and_shutdown_releases_it() {
    let f = fixture().await;
    assert!(matches!(
        Store::open(f.temp.path()).await,
        Err(CommitError::Conflict(_))
    ));
    let root = f.temp.path().to_path_buf();
    drop(f.writer);
    f.store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    let reopened = Store::open(root).await.unwrap();
    assert_eq!(reopened.sessions(None, 200).await.unwrap().data.len(), 1);
    reopened
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
}

#[tokio::test]
async fn process_child() {
    let Ok(root) = std::env::var("DOLORES_STORE_CRASH_TEST_ROOT") else {
        return;
    };
    let store = Store::open(root).await.unwrap();
    let id = std::env::var("DOLORES_STORE_CRASH_TEST_SESSION")
        .unwrap()
        .parse()
        .unwrap();
    let mut writer = store.session_writer(id).unwrap();
    let command = Command {
        principal: "crash-test".into(),
        id: std::env::var("DOLORES_STORE_CRASH_TEST_COMMAND")
            .unwrap()
            .parse()
            .unwrap(),
        fingerprint: command_fingerprint(&"crash after receipt").unwrap(),
    };
    let revision = writer.snapshot().await.unwrap().data.revision;
    writer
        .commit(SessionTransaction {
            expected_revision: revision,
            command: Some(command),
            changes: vec![SessionChange::Enqueue {
                id: RunId::new(),
                input: vec![UserContent::Text(Text::new("durable"))],
            }],
        })
        .await
        .unwrap();
    // Bypass Rust destructors, the store shutdown path, and WAL checkpointing.
    std::process::exit(23);
}

#[tokio::test]
async fn committed_command_and_outbox_survive_process_exit_without_shutdown() {
    let f = fixture().await;
    let id = f.session.id;
    let command = CommandId::new();
    drop(f.writer);
    f.store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "ownership::process_child", "--nocapture"])
        .env("DOLORES_STORE_CRASH_TEST_ROOT", f.temp.path())
        .env("DOLORES_STORE_CRASH_TEST_SESSION", id.to_string())
        .env("DOLORES_STORE_CRASH_TEST_COMMAND", command.to_string())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(23));
    let reopened = Store::open(f.temp.path()).await.unwrap();
    let snapshot = reopened.session(id).await.unwrap();
    assert_eq!(snapshot.data.runs.len(), 1);
    let receipt = reopened
        .receipt("crash-test", command)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(receipt.version, snapshot.version);
    let outbox = reopened
        .outbox(
            StoreVersion {
                epoch: receipt.version.epoch,
                seq: CommitSeq(receipt.version.seq.0 - 1),
            },
            20,
        )
        .await
        .unwrap();
    assert_eq!(outbox.data[0].version, receipt.version);
    reopened
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
}

#[tokio::test]
async fn cancelled_commit_waiter_does_not_cancel_commit_or_release_the_actor_permit() {
    use std::task::Poll;
    let Fixture {
        store,
        mut writer,
        session,
        temp,
    } = fixture().await;
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    let mut blocker = pool.begin().await.unwrap();
    sqlx::query("UPDATE store_meta SET commit_seq = commit_seq WHERE singleton = 1")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let cmd = command("accepted before waiter cancellation");
    let mut pending = Box::pin(writer.commit(SessionTransaction {
        expected_revision: 0,
        command: Some(cmd.clone()),
        changes: vec![SessionChange::Enqueue {
            id: RunId::new(),
            input: vec![UserContent::Text(Text::new("keep this input"))],
        }],
    }));
    // With an empty command queue and open admission, this poll enqueues and waits
    // for SQLite, which is deliberately blocked by the transaction above.
    assert!(matches!(
        futures_util::poll!(pending.as_mut()),
        Poll::Pending
    ));
    drop(pending);
    drop(writer);
    assert!(matches!(
        store.session_writer(session.id),
        Err(CommitError::Conflict(_))
    ));
    blocker.rollback().await.unwrap();
    // This serialized barrier waits for the accepted write, not its old waiter.
    store.collect_artifacts(Duration::ZERO).await.unwrap();
    assert!(
        store
            .receipt(&cmd.principal, cmd.id)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(store.session(session.id).await.unwrap().data.runs.len(), 1);
    assert!(store.session_writer(session.id).is_ok());
    pool.close().await;
    store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    drop(temp);
}

#[tokio::test]
async fn failed_commit_worker_is_joined_once_and_never_reports_a_clean_shutdown() {
    let Fixture {
        store,
        writer,
        temp,
        ..
    } = fixture().await;
    drop(writer);
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    sqlx::query("DROP TABLE store_meta")
        .execute(&pool)
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let first = store.shutdown_until(deadline).await.unwrap_err();
    let second = store.shutdown_until(deadline).await.unwrap_err();
    assert_eq!(first, second);
    assert!(matches!(
        Store::open(temp.path()).await,
        Err(CommitError::Conflict(_))
    ));
    pool.close().await;
    drop(store);
}
