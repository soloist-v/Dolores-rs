use super::*;

#[tokio::test]
async fn session_actor_consumes_inputs_only_at_run_boundaries_and_rejects_old_completion() {
    use dolores_core::session::actor::SessionDirectory;
    let Fixture {
        store,
        writer,
        session: _,
        temp,
    } = fixture().await;
    let directory = SessionDirectory::default();
    let actor = directory
        .spawn(
            Box::new(writer),
            HostBootId::new(),
            "system instructions".into(),
        )
        .await
        .unwrap();
    actor
        .enqueue(
            command("first input"),
            vec![UserContent::Text(Text::new("first"))],
        )
        .await
        .unwrap();
    actor
        .enqueue(
            command("second input"),
            vec![UserContent::Text(Text::new("second"))],
        )
        .await
        .unwrap();
    assert!(
        actor
            .snapshot()
            .await
            .unwrap()
            .data
            .conversation
            .messages()
            .is_empty()
    );
    let first = actor.start_next().await.unwrap().unwrap().0;
    assert!(actor.start_next().await.unwrap().is_none());
    let during_first = actor.snapshot().await.unwrap().data;
    assert_eq!(during_first.conversation.messages().len(), 2);
    assert!(matches!(
        during_first.conversation.messages()[0].as_ref(),
        Message::System { .. }
    ));
    actor.cancel(first).await.unwrap();
    let second = actor.start_next().await.unwrap().unwrap().0;
    assert_ne!(first, second);
    assert!(matches!(
        actor.finish(first, RunStatus::Answered).await,
        Err(CommitError::Conflict(_))
    ));
    let during_second = actor.snapshot().await.unwrap().data;
    assert_eq!(during_second.conversation.messages().len(), 3);
    assert_eq!(
        during_second
            .runs
            .iter()
            .filter(|run| run.status == RunStatus::Active)
            .count(),
        1
    );
    actor.finish(second, RunStatus::Answered).await.unwrap();
    directory
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    drop(temp);
}

#[tokio::test]
async fn cloned_actor_addresses_share_one_idempotent_command_owner() {
    use dolores_core::session::actor::SessionDirectory;
    let Fixture {
        store,
        writer,
        session: _,
        temp,
    } = fixture().await;
    let directory = SessionDirectory::default();
    let actor = directory
        .spawn(Box::new(writer), HostBootId::new(), String::new())
        .await
        .unwrap();
    let other_client = actor.clone();
    let cmd = command("same accepted input");
    let input = vec![UserContent::Text(Text::new("once"))];
    let (first, retry) = tokio::join!(
        actor.enqueue(cmd.clone(), input.clone()),
        other_client.enqueue(cmd, input)
    );
    assert_eq!(first.unwrap(), retry.unwrap());
    assert_eq!(actor.snapshot().await.unwrap().data.runs.len(), 1);
    directory
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    drop(temp);
}

#[tokio::test]
async fn failed_actor_shutdown_keeps_ownership_until_its_terminal_commit_succeeds() {
    use dolores_core::session::actor::SessionDirectory;
    let Fixture {
        store,
        writer,
        session,
        temp,
    } = fixture().await;
    let directory = SessionDirectory::default();
    let actor = directory
        .spawn(Box::new(writer), HostBootId::new(), String::new())
        .await
        .unwrap();
    actor
        .enqueue(
            command("active input"),
            vec![UserContent::Text(Text::new("work"))],
        )
        .await
        .unwrap();
    actor.start_next().await.unwrap().unwrap();
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER fail_run_finish BEFORE UPDATE ON runs BEGIN SELECT RAISE(ABORT, 'disk unavailable'); END")
        .execute(&pool).await.unwrap();
    assert!(
        directory
            .stop_until(
                session.id,
                tokio::time::Instant::now() + Duration::from_secs(5)
            )
            .await
            .is_err()
    );
    assert!(matches!(
        store.session_writer(session.id),
        Err(CommitError::Conflict(_))
    ));
    assert_eq!(
        actor.snapshot().await.unwrap().data.runs[0].status,
        RunStatus::Active
    );
    sqlx::query("DROP TRIGGER fail_run_finish")
        .execute(&pool)
        .await
        .unwrap();
    directory
        .stop_until(
            session.id,
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert!(store.session_writer(session.id).is_ok());
    pool.close().await;
    store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    drop(temp);
}

#[tokio::test]
async fn actor_requires_previous_boot_recovery_before_publishing_its_address() {
    use dolores_core::session::actor::SessionDirectory;
    let mut f = fixture().await;
    active(&mut f).await;
    let Fixture {
        store,
        writer,
        session,
        temp,
    } = f;
    let directory = SessionDirectory::default();
    let boot = HostBootId::new();
    assert!(matches!(
        directory.spawn(Box::new(writer), boot, String::new()).await,
        Err(CommitError::Conflict(_))
    ));
    assert!(directory.get(session.id).await.is_none());
    store.recover(boot).await.unwrap();
    let writer = store.session_writer(session.id).unwrap();
    directory
        .spawn(Box::new(writer), boot, String::new())
        .await
        .unwrap();
    directory
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    drop(temp);
}

#[tokio::test]
async fn actor_stop_timeout_retains_the_task_until_its_commit_finishes() {
    use dolores_core::session::actor::SessionDirectory;
    use std::sync::Arc;
    struct Delayed {
        writer: SessionWriter,
        entered: Arc<tokio::sync::Notify>,
        resume: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl SessionCommitter for Delayed {
        fn session_id(&self) -> SessionId {
            self.writer.session_id()
        }
        async fn snapshot(&self) -> CommitResult<Snapshot<SessionSnapshot>> {
            self.writer.snapshot().await
        }
        async fn commit(&mut self, transaction: SessionTransaction) -> CommitResult<CommitReceipt> {
            self.entered.notify_one();
            self.resume.notified().await;
            self.writer.commit(transaction).await
        }
    }
    let mut f = fixture().await;
    let (_, boot) = active(&mut f).await;
    let Fixture {
        store,
        writer,
        session,
        temp,
    } = f;
    let entered = Arc::new(tokio::sync::Notify::new());
    let resume = Arc::new(tokio::sync::Notify::new());
    let directory = SessionDirectory::default();
    directory
        .spawn(
            Box::new(Delayed {
                writer,
                entered: entered.clone(),
                resume: resume.clone(),
            }),
            boot,
            String::new(),
        )
        .await
        .unwrap();
    let stopping = directory.stop_until(
        session.id,
        tokio::time::Instant::now() + Duration::from_millis(50),
    );
    let (result, ()) = tokio::join!(stopping, entered.notified());
    assert!(matches!(result, Err(CommitError::Unavailable(_))));
    assert!(directory.get(session.id).await.is_some());
    assert!(matches!(
        store.session_writer(session.id),
        Err(CommitError::Conflict(_))
    ));
    resume.notify_one();
    directory
        .stop_until(
            session.id,
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert!(directory.get(session.id).await.is_none());
    assert!(
        store
            .session(session.id)
            .await
            .unwrap()
            .data
            .runs
            .is_empty()
    );
    store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    drop(temp);
}
