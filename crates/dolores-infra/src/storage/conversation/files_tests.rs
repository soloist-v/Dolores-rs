use super::*;
use crate::storage::SessionStore;
use base64::Engine;
use rig_core::message::{
    Message, ToolCall, ToolFunction, ToolName, ToolResultContent, UserContent,
};
use serde_json::json;
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6XkAAAAASUVORK5CYII=";
fn bytes() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap()
}
fn image() -> UserContent {
    UserContent::image_base64(PNG, Some(rig_core::message::ImageMediaType::PNG), None)
}
fn row(message: Message) -> ConversationData {
    ConversationData::from_message(chrono::Utc::now(), 0, "run", message, None, false, None)
}
fn profile() -> crate::model::ModelProfile {
    crate::model::ModelProfile::new(
        "vision".into(),
        crate::model::ModelCapabilities::with_input_modality(crate::model::ModelModality::Image),
        None,
        None,
        1,
        1.0,
        0,
        json!({}),
    )
    .unwrap()
}
async fn session() -> (tempfile::TempDir, SessionStore) {
    let temp = tempfile::tempdir().unwrap();
    let store = SessionStore::open("files-test".into(), temp.path(), None)
        .await
        .unwrap();
    (temp, store)
}

#[tokio::test]
async fn images_are_lazy_deduplicated_and_preserved_on_every_request() {
    let (_temp, store) = session().await;
    let first = row(Message::User {
        content: vec![UserContent::text("  unchanged\n"), image()],
    });
    let seq = first
        .append_import(store.conversation_pool())
        .await
        .unwrap();
    assert_eq!(
        first
            .append_import(store.conversation_pool())
            .await
            .unwrap(),
        seq
    );
    row(Message::User {
        content: vec![image()],
    })
    .append_import(store.conversation_pool())
    .await
    .unwrap();
    let files: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM files")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(files, 1);
    let refs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM message_file_refs")
        .fetch_one(store.read_pool())
        .await
        .unwrap();
    assert_eq!(refs, 2);
    let raw: Vec<String> = sqlx::query_scalar("SELECT content_json FROM messages")
        .fetch_all(store.read_pool())
        .await
        .unwrap();
    assert!(raw.iter().all(|s| !s.contains(PNG) && s.contains("$file")));
    let loaded = records::load(store.read_pool(), &first.message_id)
        .await
        .unwrap();
    let Message::User { content } = &loaded.message else {
        panic!()
    };
    assert!(
        matches!(&content[1],UserContent::Image(image) if matches!(&image.data,rig_core::message::DocumentSourceKind::Url(url) if url.starts_with("file://")))
    );
    for _ in 0..3 {
        let mut request = vec![
            loaded.message.clone(),
            Message::assistant("observed"),
            Message::user("again"),
        ];
        crate::input::prepare_media(&mut request, &profile())
            .await
            .unwrap();
        assert!(serde_json::to_string(&request).unwrap().contains(PNG));
        assert!(!serde_json::to_string(&request).unwrap().contains("file://"));
    }
    let mut unsupported = profile();
    unsupported.capabilities = Default::default();
    assert!(
        crate::input::prepare_media(&mut [loaded.message], &unsupported)
            .await
            .is_err()
    );
    maintenance::verify(store.read_pool()).await.unwrap();
}

#[tokio::test]
async fn nested_tool_images_survive_archive_relocation_without_the_original_store() {
    let (original, store) = session().await;
    let call = ToolCall::from_wire(
        "capture",
        ToolFunction::new(ToolName::new("capture").unwrap(), json!({})),
    );
    let message = Message::User {
        content: vec![UserContent::ToolResult(call.result(vec![
            ToolResultContent::image_base64(
                PNG,
                Some(rig_core::message::ImageMediaType::PNG),
                None,
            ),
        ]))],
    };
    let saved = row(message);
    saved
        .append_import(store.conversation_pool())
        .await
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("session.zip");
    maintenance::export(store.read_pool(), &archive)
        .await
        .unwrap();
    let dest = temp.path().join("relocated");
    std::fs::create_dir_all(&dest).unwrap();
    maintenance::import(&archive, &dest.join("conversation.db"), "relocated")
        .await
        .unwrap();
    store.close_pools().await;
    drop(store);
    original.close().unwrap();
    let restored = SessionStore::open_existing("relocated".into(), &dest)
        .await
        .unwrap();
    let loaded = records::load(restored.read_pool(), &saved.message_id)
        .await
        .unwrap();
    let mut messages = vec![loaded.message];
    crate::input::prepare_media(&mut messages, &profile())
        .await
        .unwrap();
    assert!(serde_json::to_string(&messages).unwrap().contains(PNG));
    maintenance::verify(restored.read_pool()).await.unwrap();
    assert_eq!(
        maintenance::collect_unused(restored.conversation_pool())
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn copied_child_images_are_owned_by_the_child_after_parent_removal() {
    let (parent_dir, parent) = session().await;
    let saved = row(Message::User {
        content: vec![image()],
    });
    saved
        .append_import(parent.conversation_pool())
        .await
        .unwrap();
    let parent_message = records::load(parent.read_pool(), &saved.message_id)
        .await
        .unwrap();
    let (_child_dir, child) = session().await;
    let copy = row(parent_message.message);
    copy.append_import(child.conversation_pool()).await.unwrap();
    parent.close_pools().await;
    drop(parent);
    parent_dir.close().unwrap();
    let loaded = records::load(child.read_pool(), &copy.message_id)
        .await
        .unwrap();
    let mut request = vec![loaded.message];
    crate::input::prepare_media(&mut request, &profile())
        .await
        .unwrap();
    assert!(serde_json::to_string(&request).unwrap().contains(PNG));
}

#[tokio::test]
async fn failed_commit_leaves_only_recoverable_orphans_and_corruption_is_never_overwritten() {
    let (_temp, store) = session().await;
    sqlx::query("CREATE TRIGGER reject_message BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'fault after file publication'); END").execute(store.conversation_pool()).await.unwrap();
    assert!(
        row(Message::User {
            content: vec![image()]
        })
        .append_import(store.conversation_pool())
        .await
        .is_err()
    );
    let id = blake3::hash(&bytes()).to_hex().to_string();
    let file_store = files::FileStore::for_pool(store.read_pool()).unwrap();
    assert!(file_store.path(&id).unwrap().is_file());
    maintenance::collect_unused(store.conversation_pool())
        .await
        .unwrap();
    assert!(!file_store.path(&id).unwrap().exists());
    sqlx::query("DROP TRIGGER reject_message")
        .execute(store.conversation_pool())
        .await
        .unwrap();
    row(Message::User {
        content: vec![image()],
    })
    .append_import(store.conversation_pool())
    .await
    .unwrap();
    std::fs::write(file_store.path(&id).unwrap(), b"corrupt").unwrap();
    assert!(
        row(Message::User {
            content: vec![image()]
        })
        .append_import(store.conversation_pool())
        .await
        .is_err()
    );
    assert!(maintenance::verify(store.read_pool()).await.is_err());
    assert_eq!(
        std::fs::read(file_store.path(&id).unwrap()).unwrap(),
        b"corrupt"
    );
}

#[tokio::test]
async fn gc_waits_for_the_file_publication_commit_boundary() {
    let (_temp, store) = session().await;
    let guard = files::lock(store.conversation_pool()).await.unwrap();
    let mut tx = store.conversation_pool().begin().await.unwrap();
    let id = resources::put(&mut tx, b"not committed yet").await.unwrap();
    let pool = store.conversation_pool().clone();
    let collector = tokio::spawn(async move { maintenance::collect_unused(&pool).await });
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(!collector.is_finished());
    tx.rollback().await.unwrap();
    drop(guard);
    collector.await.unwrap().unwrap();
    assert!(
        !files::FileStore::for_pool(store.read_pool())
            .unwrap()
            .path(&id)
            .unwrap()
            .exists()
    );
}

#[tokio::test]
async fn v2_migration_keeps_message_identity_order_epoch_and_original_backup() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("conversation.db");
    // Historical v2 schema fixture. Only the old byte catalog and reference names differ.
    let mut ddl = schema::SQL
        .replace(include_str!("cooperation.sql"), "")
        .replace(include_str!("file_changes.sql"), "");
    let start = ddl.find("CREATE TABLE input_sources").unwrap();
    let end = ddl.find("CREATE TABLE agent_configuration").unwrap();
    ddl.replace_range(start..end, "");
    let start = ddl.find("CREATE TABLE agent_configuration").unwrap();
    ddl.truncate(start);
    ddl.push_str("PRAGMA user_version=2;");
    let a = ddl.find("CREATE TABLE files (").unwrap();
    let b = ddl.find("CREATE TABLE messages (").unwrap();
    ddl.replace_range(a..b,"CREATE TABLE resource_blobs(hash TEXT PRIMARY KEY,byte_length INTEGER NOT NULL,data BLOB NOT NULL); CREATE TABLE resource_links(owner_hash TEXT REFERENCES resource_blobs(hash),dependency_hash TEXT REFERENCES resource_blobs(hash),PRIMARY KEY(owner_hash,dependency_hash));\n");
    ddl = ddl
        .replace(
            "REFERENCES files(file_id)",
            "REFERENCES resource_blobs(hash)",
        )
        .replace("message_file_refs", "message_blob_refs")
        .replace(
            "file_id TEXT NOT NULL REFERENCES resource_blobs(hash)",
            "hash TEXT NOT NULL REFERENCES resource_blobs(hash)",
        )
        .replace("ON files BEGIN", "ON resource_blobs BEGIN")
        .replace("CHECK(format_version IN (1,2))", "CHECK(format_version=1)")
        .replace("PRAGMA user_version=5", "PRAGMA user_version=2");
    let pool = crate::database::crud::open_sqlite_pool(&db).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(ddl))
        .execute(&pool)
        .await
        .unwrap();
    use crate::database::model::Table;
    crate::database::model::AgentInputRequestData::create_schema(&pool)
        .await
        .unwrap();
    crate::database::model::AgentPlanData::create_schema(&pool)
        .await
        .unwrap();
    crate::database::model::ToolCatalogData::create_schema(&pool)
        .await
        .unwrap();
    let id = blake3::hash(&bytes()).to_hex().to_string();
    sqlx::query("INSERT INTO resource_blobs VALUES(?,?,?)")
        .bind(&id)
        .bind(bytes().len() as i64)
        .bind(bytes())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO context_epochs VALUES(0,NULL,NULL,'initial','[\"photo\"]',NULL,'2026-10-30')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO session_meta VALUES(1,'old','old-generation',2,0,1,7,1,0)")
        .execute(&pool)
        .await
        .unwrap();
    let facts = json!([{"fact":"messages_applied","run_id":"","version":1,"messages":[{"$message":"photo"}],"reset":true}]);
    sqlx::query("INSERT INTO commits VALUES(1,'seed','stable-fingerprint',1,?,'2026-10-30')")
        .bind(facts.to_string())
        .execute(&pool)
        .await
        .unwrap();
    let content = json!({"role":"user","content":[{"type":"image","data":{"$resource":id,"encoding":"base64"},"media_type":"png"}]});
    sqlx::query("INSERT INTO messages VALUES(7,'photo',0,NULL,'user','import','original',NULL,'complete','rig.message',1,?,'2026-10-30T00:00:00Z',1)").bind(content.to_string()).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO message_blob_refs VALUES('photo','/content/0/data',?)")
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO context_checkpoint VALUES(1,1,1,0,'[\"photo\"]')")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let report = migration::migrate(&db, "old").await.unwrap().unwrap();
    assert_eq!(report.messages, 1);
    assert!(report.backup.is_file());
    let store = SessionStore::open_existing("old".into(), temp.path())
        .await
        .unwrap();
    let loaded = records::load(store.read_pool(), "photo").await.unwrap();
    assert_eq!(loaded.id, 7);
    assert_eq!(loaded.epoch, 0);
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type='table'")
            .fetch_all(store.read_pool())
            .await
            .unwrap();
    assert!(tables.contains(&"files".into()));
    assert!(!tables.contains(&"resource_blobs".into()));
    let mut messages = vec![loaded.message];
    crate::input::prepare_media(&mut messages, &profile())
        .await
        .unwrap();
    assert!(serde_json::to_string(&messages).unwrap().contains(PNG));
    let backup = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&report.backup)
            .read_only(true),
    )
    .await
    .unwrap();
    let original: Vec<u8> = sqlx::query_scalar("SELECT data FROM resource_blobs")
        .fetch_one(&backup)
        .await
        .unwrap();
    assert_eq!(original, bytes());
    backup.close().await;
    let imported = temp.path().join("old-archive");
    std::fs::create_dir(&imported).unwrap();
    maintenance::import(
        &report.backup,
        &imported.join("conversation.db"),
        "converted",
    )
    .await
    .unwrap();
    let converted = SessionStore::open_existing("converted".into(), &imported)
        .await
        .unwrap();
    maintenance::verify(converted.read_pool()).await.unwrap();
}

#[tokio::test]
async fn history_reads_metadata_without_hydrating_protocol_or_native_files() {
    let (_temp, store) = session().await;
    let message = Message::Assistant(rig_core::message::AssistantMessage::new(vec![
        rig_core::message::AssistantContent::Text(rig_core::message::Text::new("visible"))
            .with_native(json!({"type":"text","text":"visible","private_payload":"opaque"})),
    ]));
    let saved = row(message);
    saved
        .append_import(store.conversation_pool())
        .await
        .unwrap();
    let native: String =
        sqlx::query_scalar("SELECT file_id FROM message_file_refs WHERE slot LIKE '%/native'")
            .fetch_one(store.read_pool())
            .await
            .unwrap();
    std::fs::remove_file(
        files::FileStore::for_pool(store.read_pool())
            .unwrap()
            .path(&native)
            .unwrap(),
    )
    .unwrap();
    let history = records::load(store.read_pool(), &saved.message_id)
        .await
        .unwrap();
    assert_eq!(codec::text(&history.message), "visible");
    assert!(history.ext_data.as_ref().unwrap().get("protocol").is_none());
    assert!(
        records::load_record_on(
            &mut *store.read_pool().acquire().await.unwrap(),
            &saved.message_id
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn export_copies_only_the_snapshot_file_closure() {
    let (_temp, store) = session().await;
    let orphan = resources::put(
        &mut *store.conversation_pool().acquire().await.unwrap(),
        b"unreferenced",
    )
    .await
    .unwrap();
    row(Message::User {
        content: vec![image()],
    })
    .append_import(store.conversation_pool())
    .await
    .unwrap();
    let archive = tempfile::tempdir().unwrap();
    let file = archive.path().join("conversation.zip");
    maintenance::export(store.read_pool(), &file).await.unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(file).unwrap()).unwrap();
    assert!(
        zip.by_name(&files::FileStore::relative(&orphan).unwrap())
            .is_err()
    );
    assert!(
        resources::get(store.read_pool(), &orphan).await.is_ok(),
        "export must not change the original catalog"
    );
}

#[tokio::test]
async fn native_image_fingerprints_and_noncanonical_base64_survive_lazy_storage() {
    let (_temp, store) = session().await;
    let spelling = format!(" {PNG}\n");
    let user = UserContent::image_base64(
        &spelling,
        Some(rig_core::message::ImageMediaType::PNG),
        None,
    );
    let UserContent::Image(image) = user else {
        panic!()
    };
    let message = Message::Assistant(rig_core::message::AssistantMessage::new(vec![
        rig_core::message::AssistantContent::Image(image)
            .with_native(json!({"type":"image","original":"kept"})),
    ]));
    let saved = row(message.clone());
    saved
        .append_import(store.conversation_pool())
        .await
        .unwrap();
    assert!(saved.append_import(store.conversation_pool()).await.is_ok());
    let restored = records::load_record_on(
        &mut *store.read_pool().acquire().await.unwrap(),
        &saved.message_id,
    )
    .await
    .unwrap();
    let mut messages = vec![restored.message];
    crate::input::prepare_media(&mut messages, &profile())
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(&messages[0]).unwrap(),
        serde_json::to_value(message).unwrap()
    );
    maintenance::verify(store.read_pool()).await.unwrap();
    assert_eq!(
        maintenance::collect_unused(store.conversation_pool())
            .await
            .unwrap(),
        0
    );
}
