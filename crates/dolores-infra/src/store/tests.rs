use super::Store;
use dolores_core::commit::CommitError;
use std::time::Duration;

#[tokio::test]
async fn successful_shutdown_unlocks_even_with_a_duplicate_file_description() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path()).await.unwrap();
    // A concurrent process spawn can temporarily retain the same open description.
    // Hold an explicit duplicate to make that timing window deterministic.
    let inherited = store
        .inner
        .ownership
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .try_clone()
        .unwrap();
    assert!(matches!(
        Store::open(temp.path()).await,
        Err(CommitError::Conflict(_))
    ));
    store
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    let reopened = Store::open(temp.path()).await.unwrap();
    reopened
        .shutdown_until(tokio::time::Instant::now() + Duration::from_secs(5))
        .await
        .unwrap();
    drop(inherited);
}
