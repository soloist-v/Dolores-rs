use super::*;

#[tokio::test]
async fn outbox_pages_advance_by_delivered_batches_instead_of_the_snapshot_head() {
    let mut f = fixture().await;
    let head = f.store.version().await.unwrap();
    for name in ["a", "b", "c"] {
        commit(
            &mut f.writer,
            vec![SessionChange::Rename { name: name.into() }],
        )
        .await;
    }
    let mut cursor = head;
    let mut seen = Vec::new();
    loop {
        let page = f.store.outbox(cursor, 1).await.unwrap();
        assert!(page.version.seq >= page.next.seq);
        assert_eq!(page.data.len(), 1);
        assert_eq!(page.next, page.data[0].version);
        seen.push(page.next.seq.0);
        cursor = page.next;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(seen, vec![head.seq.0 + 1, head.seq.0 + 2, head.seq.0 + 3]);
    let empty = f.store.outbox(cursor, 100).await.unwrap();
    assert!(empty.data.is_empty());
    assert!(!empty.has_more);
    assert_eq!(empty.next, cursor);
    close(f).await;
}

#[tokio::test]
async fn expired_foreign_and_future_outbox_cursors_require_resync() {
    let f = fixture().await;
    let head = f.store.version().await.unwrap();
    let zero = StoreVersion {
        seq: CommitSeq(0),
        ..head
    };
    f.store.prune_outbox(head).await.unwrap();
    assert!(matches!(
        f.store.outbox(zero, 100).await,
        Err(CommitError::Conflict(_))
    ));
    let from_floor = f.store.outbox(head, 100).await.unwrap();
    assert_eq!(from_floor.data.len(), 1);
    assert_eq!(from_floor.data[0].version.seq.0, head.seq.0 + 1);
    assert!(matches!(
        f.store
            .outbox(
                StoreVersion {
                    epoch: StoreEpoch::new(),
                    ..head
                },
                100
            )
            .await,
        Err(CommitError::Conflict(_))
    ));
    assert!(matches!(
        f.store
            .outbox(
                StoreVersion {
                    seq: CommitSeq(head.seq.0 + 2),
                    ..head
                },
                100
            )
            .await,
        Err(CommitError::Conflict(_))
    ));
    let before = f.store.version().await.unwrap();
    assert!(
        f.store
            .prune_outbox(StoreVersion {
                epoch: StoreEpoch::new(),
                ..head
            })
            .await
            .is_err()
    );
    assert_eq!(f.store.version().await.unwrap(), before);
    close(f).await;
}

#[tokio::test]
async fn missing_outbox_record_cannot_be_silently_skipped() {
    let f = fixture().await;
    let head = f.store.version().await.unwrap();
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        f.temp.path().join("data.sqlite3").display()
    ))
    .await
    .unwrap();
    sqlx::query("DELETE FROM outbox WHERE commit_seq = 1")
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        f.store
            .outbox(
                StoreVersion {
                    seq: CommitSeq(0),
                    ..head
                },
                100
            )
            .await,
        Err(CommitError::Corrupt(_))
    ));
    pool.close().await;
    close(f).await;
}
