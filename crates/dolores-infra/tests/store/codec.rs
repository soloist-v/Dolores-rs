use super::*;

#[tokio::test]
async fn unsupported_codec_is_an_error_instead_of_empty_history() {
    let mut f = fixture().await;
    active(&mut f).await;
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        f.temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    sqlx::query("UPDATE conversation_changes SET record = json_set(record, '$.version', 999)")
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        f.writer.snapshot().await,
        Err(CommitError::Corrupt(_))
    ));
    pool.close().await;
    close(f).await;
}

#[tokio::test]
async fn newer_store_schema_is_refused_without_reinitializing_user_data() {
    let Fixture {
        store,
        writer,
        session,
        temp,
    } = fixture().await;
    drop(writer);
    let before = store.version().await.unwrap();
    store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    sqlx::query("PRAGMA user_version = 99")
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        Store::open(temp.path()).await,
        Err(CommitError::Corrupt(_))
    ));
    let name: String = sqlx::query_scalar("SELECT name FROM sessions WHERE id = ?")
        .bind(session.id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(name, "session");
    sqlx::query("PRAGMA user_version = 1")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let reopened = Store::open(temp.path()).await.unwrap();
    assert_eq!(reopened.version().await.unwrap(), before);
    reopened
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
}

#[tokio::test]
async fn corrupt_sql_types_are_reported_instead_of_panicking_or_becoming_empty_history() {
    let mut f = fixture().await;
    let (run, _) = active(&mut f).await;
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        f.temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    sqlx::query("UPDATE runs SET input = x'010203' WHERE id = ?")
        .bind(run.to_string())
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        f.writer.snapshot().await,
        Err(CommitError::Corrupt(_))
    ));
    pool.close().await;
    close(f).await;
}

#[tokio::test]
async fn exhausted_commit_sequence_rolls_back_without_wrapping_the_watermark() {
    let mut f = fixture().await;
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        f.temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    sqlx::query("UPDATE store_meta SET commit_seq = 9223372036854775807")
        .execute(&pool)
        .await
        .unwrap();
    let before = f.writer.snapshot().await.unwrap();
    assert!(matches!(
        f.writer
            .commit(SessionTransaction {
                expected_revision: before.data.revision,
                command: None,
                changes: vec![SessionChange::Rename {
                    name: "must roll back".into()
                }]
            })
            .await,
        Err(CommitError::Corrupt(_))
    ));
    assert_eq!(f.store.version().await.unwrap(), before.version);
    assert_eq!(
        f.writer.snapshot().await.unwrap().data.session.name,
        "session"
    );
    pool.close().await;
    close(f).await;
}
