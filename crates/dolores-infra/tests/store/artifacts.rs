use super::*;

#[tokio::test]
async fn artifacts_are_verified_and_protected_by_leases_and_committed_references() {
    let mut f = fixture().await;
    let saved = f.store.artifacts().put(b"saved").await.unwrap();
    let saved_hash = saved.hash().to_string();
    f.writer
        .retain_artifact(saved, "application/octet-stream".into())
        .await
        .unwrap();
    let active = f.store.artifacts().put(b"not attached yet").await.unwrap();
    let active_hash = active.hash().to_string();
    let orphan = f.store.artifacts().put(b"orphan").await.unwrap();
    drop(orphan);
    assert_eq!(f.store.collect_artifacts(Duration::ZERO).await.unwrap(), 1);
    assert_eq!(active.read().await.unwrap(), b"not attached yet");
    drop(active);
    assert_eq!(f.store.collect_artifacts(Duration::ZERO).await.unwrap(), 1);
    assert!(f.store.artifacts().get(&active_hash).await.is_err());
    assert_eq!(
        f.store
            .artifacts()
            .get(&saved_hash)
            .await
            .unwrap()
            .read()
            .await
            .unwrap(),
        b"saved"
    );
    assert!(f.store.artifacts().get("../../data.sqlite3").await.is_err());
    close(f).await;
}
