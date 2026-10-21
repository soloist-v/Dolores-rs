use super::*;

#[tokio::test]
async fn sdk_changes_and_read_projection_preserve_message_identity() {
    let mut f = fixture().await;
    let (run, _) = active(&mut f).await;
    let snapshot = f.writer.snapshot().await.unwrap();
    assert_eq!(snapshot.data.conversation.revision(), 1);
    let page = f
        .store
        .timeline(f.session.id, snapshot.data.context, None, 20)
        .await
        .unwrap();
    assert_eq!(page.version, snapshot.version);
    assert_eq!(page.data[0], snapshot.data.conversation.entry(0).unwrap());
    assert_eq!(page.data.len(), 1);
    let original = page.data[0].clone();
    let mut conversation = snapshot.data.conversation;
    conversation.push(Message::assistant("first answer"));
    conversation.push(Message::user("follow up"));
    commit(
        &mut f.writer,
        vec![SessionChange::Edit(ConversationEdit {
            expected: snapshot.data.context,
            run,
            changes: conversation.take_unsaved(),
            observations: vec![],
        })],
    )
    .await;
    let head = f.writer.snapshot().await.unwrap().data;
    let mut conversation = head.conversation;
    conversation.splice(
        1..2,
        [rig_core::conversation::Entry::new(Message::assistant(
            "corrected answer",
        ))],
        rig_core::conversation::Author::plugin("edit-test"),
    );
    commit(
        &mut f.writer,
        vec![SessionChange::Edit(ConversationEdit {
            expected: head.context,
            run,
            changes: conversation.take_unsaved(),
            observations: vec![],
        })],
    )
    .await;
    let head = f.writer.snapshot().await.unwrap();
    assert!(matches!(
        f.store
            .timeline(f.session.id, page.context, page.next, 1)
            .await,
        Err(CommitError::Conflict(_))
    ));
    let page = f
        .store
        .timeline(f.session.id, head.data.context, None, 20)
        .await
        .unwrap();
    assert_eq!(page.version, head.version);
    assert_eq!(page.data[0], original);
    assert_eq!(page.data.len(), 3);
    for (i, entry) in page.data.iter().enumerate() {
        assert_eq!(*entry, head.data.conversation.entry(i).unwrap());
    }
    let first = f
        .store
        .timeline(f.session.id, head.data.context, None, 1)
        .await
        .unwrap();
    assert!(first.has_more);
    assert_eq!(first.next, page.data[0].id);
    let remaining = f
        .store
        .timeline(f.session.id, head.data.context, first.next, 20)
        .await
        .unwrap();
    assert!(!remaining.has_more);
    assert_eq!(remaining.data, page.data[1..]);
    close(f).await;
}

#[tokio::test]
async fn queue_order_uses_commits_even_when_wall_clock_moves_backwards() {
    let mut f = fixture().await;
    let first = RunId::new();
    let second = RunId::new();
    for id in [first, second] {
        commit(
            &mut f.writer,
            vec![SessionChange::Enqueue {
                id,
                input: vec![UserContent::Text(Text::new("queued"))],
            }],
        )
        .await;
    }
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        f.temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    sqlx::query("UPDATE runs SET created_at = ? WHERE id = ?")
        .bind(chrono::Utc::now() - chrono::Duration::days(1))
        .bind(second.to_string())
        .execute(&pool)
        .await
        .unwrap();
    let snapshot = f.writer.snapshot().await.unwrap().data;
    assert_eq!(
        snapshot.runs.iter().map(|run| run.id).collect::<Vec<_>>(),
        vec![first, second]
    );
    assert_eq!(
        dolores_core::agent::machine::RunMachine::start_next(&snapshot, HostBootId::new(), "")
            .unwrap()
            .unwrap()
            .0,
        first
    );
    pool.close().await;
    close(f).await;
}
