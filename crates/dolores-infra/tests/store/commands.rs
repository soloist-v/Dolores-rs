use super::*;

#[tokio::test]
async fn project_and_session_indexes_have_the_same_committed_watermark() {
    let f = fixture().await;
    let projects = f.store.projects().await.unwrap();
    let sessions = f
        .store
        .sessions(Some(f.session.project), 200)
        .await
        .unwrap();
    assert_eq!(projects.version, sessions.version);
    assert_eq!(sessions.data[0].id, f.session.id);
    let outbox = f
        .store
        .outbox(
            StoreVersion {
                epoch: sessions.version.epoch,
                seq: CommitSeq(0),
            },
            200,
        )
        .await
        .unwrap();
    let last = outbox.data.last().unwrap();
    assert!(last.keys.contains(&Invalidation::Project {
        id: f.session.project
    }));
    assert!(last.keys.contains(&Invalidation::Sessions));
    assert_eq!(last.version, sessions.version);
    close(f).await;
}

#[tokio::test]
async fn concurrent_create_retry_returns_original_identity_and_no_second_session() {
    let f = fixture().await;
    let cmd = command("create another session with normalized arguments");
    let mut first = f.session.clone();
    first.id = SessionId::new();
    first.branch = BranchId::new();
    let mut retry = first.clone();
    retry.id = SessionId::new();
    retry.branch = BranchId::new();
    let before = f.store.version().await.unwrap();
    let (a, b) = tokio::join!(
        f.store.create_session(first.clone(), cmd.clone()),
        f.store.create_session(retry, cmd.clone())
    );
    assert_eq!(a.as_ref().unwrap(), b.as_ref().unwrap());
    assert_eq!(
        a.unwrap().effect,
        CommitEffect::SessionCreated { id: first.id }
    );
    assert_eq!(f.store.sessions(None, 200).await.unwrap().data.len(), 2);
    assert_eq!(f.store.version().await.unwrap().seq.0, before.seq.0 + 1);
    close(f).await;
}

#[tokio::test]
async fn same_command_retry_precedes_revision_check_and_changed_arguments_conflict() {
    let mut f = fixture().await;
    let cmd = command("enqueue one input");
    let tx = SessionTransaction {
        expected_revision: 0,
        command: Some(cmd.clone()),
        changes: vec![SessionChange::Enqueue {
            id: RunId::new(),
            input: vec![UserContent::Text(Text::new("hello"))],
        }],
    };
    let receipt = f.writer.commit(tx.clone()).await.unwrap();
    assert_eq!(f.writer.commit(tx.clone()).await.unwrap(), receipt);
    assert_eq!(f.writer.snapshot().await.unwrap().data.runs.len(), 1);
    let mut altered = tx;
    altered.command.as_mut().unwrap().fingerprint = command_fingerprint(&"different").unwrap();
    assert!(matches!(
        f.writer.commit(altered).await,
        Err(CommitError::Conflict(_))
    ));
    close(f).await;
}

#[tokio::test]
async fn outbox_failure_rolls_back_fact_index_receipt_revision_and_watermark() {
    let mut f = fixture().await;
    let before = f.store.version().await.unwrap();
    let mut wakeup = f.store.subscribe_commits();
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        f.temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER fail_outbox BEFORE INSERT ON outbox BEGIN SELECT RAISE(ABORT, 'injected disk failure'); END")
        .execute(&pool).await.unwrap();
    let cmd = command("transaction must roll back");
    let tx = SessionTransaction {
        expected_revision: 0,
        command: Some(cmd.clone()),
        changes: vec![
            SessionChange::Rename {
                name: "must not appear".into(),
            },
            SessionChange::Enqueue {
                id: RunId::new(),
                input: vec![UserContent::Text(Text::new("not accepted"))],
            },
        ],
    };
    assert!(f.writer.commit(tx.clone()).await.is_err());
    let snapshot = f.writer.snapshot().await.unwrap();
    assert_eq!(snapshot.version, before);
    assert_eq!(snapshot.data.session.name, "session");
    assert_eq!(snapshot.data.revision, 0);
    assert!(snapshot.data.runs.is_empty());
    assert!(
        f.store
            .receipt(&cmd.principal, cmd.id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(!wakeup.has_changed().unwrap());
    sqlx::query("DROP TRIGGER fail_outbox")
        .execute(&pool)
        .await
        .unwrap();
    f.writer.commit(tx).await.unwrap();
    wakeup.changed().await.unwrap();
    assert_eq!(
        f.writer.snapshot().await.unwrap().data.session.name,
        "must not appear"
    );
    pool.close().await;
    close(f).await;
}

#[tokio::test]
async fn rejected_batch_does_not_partially_rename_a_session() {
    let mut f = fixture().await;
    let result = f
        .writer
        .commit(SessionTransaction {
            expected_revision: 0,
            command: None,
            changes: vec![
                SessionChange::Rename {
                    name: "invalid batch".into(),
                },
                SessionChange::Finish {
                    id: RunId::new(),
                    status: RunStatus::Answered,
                },
            ],
        })
        .await;
    assert!(matches!(result, Err(CommitError::Conflict(_))));
    assert_eq!(
        f.writer.snapshot().await.unwrap().data.session.name,
        "session"
    );
    close(f).await;
}

#[test]
fn command_fingerprint_is_independent_of_nested_object_key_order() {
    let a: serde_json::Value =
        serde_json::from_str(r#"{"b":{"y":2,"x":1},"a":[{"d":4,"c":3}]}"#).unwrap();
    let b: serde_json::Value =
        serde_json::from_str(r#"{"a":[{"c":3,"d":4}],"b":{"x":1,"y":2}}"#).unwrap();
    assert_eq!(
        command_fingerprint(&a).unwrap(),
        command_fingerprint(&b).unwrap()
    );
    assert_ne!(
        command_fingerprint(&a).unwrap(),
        command_fingerprint(&serde_json::json!({"a": []})).unwrap()
    );
}

#[tokio::test]
async fn foreign_key_failure_cannot_publish_a_session_or_receipt() {
    let f = fixture().await;
    let before = f.store.version().await.unwrap();
    let mut session = f.session.clone();
    session.id = SessionId::new();
    session.branch = BranchId::new();
    session.project = ProjectId::new();
    let cmd = command("bad project association");
    assert!(f.store.create_session(session, cmd.clone()).await.is_err());
    assert_eq!(f.store.version().await.unwrap(), before);
    assert_eq!(f.store.sessions(None, 200).await.unwrap().data.len(), 1);
    assert!(
        f.store
            .receipt(&cmd.principal, cmd.id)
            .await
            .unwrap()
            .is_none()
    );
    close(f).await;
}

#[tokio::test]
async fn parent_session_must_belong_to_the_same_live_project() {
    let f = fixture().await;
    let other_project = Project {
        id: ProjectId::new(),
        name: "other".into(),
        workspace: None,
    };
    f.store
        .create_project(other_project.clone(), command("other project"))
        .await
        .unwrap();
    let child = NewSession {
        id: SessionId::new(),
        branch: BranchId::new(),
        project: other_project.id,
        parent: Some(f.session.id),
        ..f.session.clone()
    };
    let before = f.store.version().await.unwrap();
    assert!(matches!(
        f.store
            .create_session(child, command("cross-project child"))
            .await,
        Err(CommitError::Conflict(_))
    ));
    assert_eq!(f.store.version().await.unwrap(), before);
    close(f).await;
}
