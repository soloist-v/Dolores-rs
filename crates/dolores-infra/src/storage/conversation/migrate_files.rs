//! Offline v2 -> v3 conversion. Preserve every identity, fact and byte; only the
//! byte backing and reference catalog change. The old database stays as backup.
use super::{migration::MigrationReport, resources, schema};
use anyhow::{Context, Result, ensure};
use sqlx::Row;
use std::path::Path;

pub async fn migrate(path: &Path, session: &str) -> Result<MigrationReport> {
    let owner = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("runtime.lock"))?;
    fs2::FileExt::try_lock_exclusive(&owner)
        .context("conversation is still owned by a running agent")?;
    let store = super::files::FileStore::new(path.parent().context("missing session root")?);
    let _files = store.lock().await?;
    let source = crate::database::crud::open_sqlite_pool(path).await?;
    ensure!(
        schema::version(&source).await? == 2,
        "migration source changed"
    );
    let original: String = sqlx::query_scalar("SELECT session_id FROM session_meta")
        .fetch_one(&source)
        .await?;
    ensure!(
        original == session,
        "conversation belongs to another session"
    );
    let busy: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&source)
        .await?;
    ensure!(busy.0 == 0, "conversation has active readers");
    let backup = path.with_extension(format!("v2-{}.db", uuid::Uuid::now_v7()));
    sqlx::query("VACUUM INTO ?")
        .bind(backup.to_string_lossy().as_ref())
        .execute(&source)
        .await?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&backup)?
        .sync_all()?;
    source.close().await;
    let prepared = path.with_extension(format!("migrating-{}.db", uuid::Uuid::now_v7()));
    let target = crate::database::crud::open_sqlite_pool(&prepared).await?;
    sqlx::raw_sql(schema::SQL).execute(&target).await?;
    crate::database::model::create_agent_schema(&target).await?;
    let mut connection = target.acquire().await?;
    sqlx::query("ATTACH DATABASE ? AS previous")
        .bind(backup.to_string_lossy().as_ref())
        .execute(&mut *connection)
        .await?;
    use sqlx::Acquire;
    let mut tx = connection.begin().await?;
    sqlx::query("PRAGMA defer_foreign_keys=ON")
        .execute(&mut *tx)
        .await?;
    let source = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&backup)
            .read_only(true),
    )
    .await?;
    use futures_util::TryStreamExt;
    let mut blobs = sqlx::query_as::<_, (String, i64, Vec<u8>)>(
        "SELECT hash,byte_length,data FROM resource_blobs",
    )
    .fetch(&source);
    while let Some((id, size, bytes)) = blobs.try_next().await? {
        ensure!(
            size == bytes.len() as i64 && blake3::hash(&bytes).to_hex().as_str() == id,
            "legacy resource failed verification"
        );
        let mime = crate::input::detect_image_mime(&bytes).unwrap_or("application/octet-stream");
        ensure!(
            resources::put_typed(&mut tx, &bytes, mime).await? == id,
            "resource identity changed"
        );
    }
    drop(blobs);
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM previous.sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(&mut *tx)
    .await?;
    for old in tables {
        if old == "resource_blobs" || old == "message_blob_refs" {
            continue;
        }
        if old == "messages" {
            let mut messages = sqlx::query("SELECT * FROM messages ORDER BY seq").fetch(&source);
            while let Some(row) = messages.try_next().await? {
                ensure!(
                    row.get::<String, _>("content_codec") == "rig.message"
                        && row.get::<i64, _>("format_version") == 1,
                    "unsupported legacy message codec"
                );
                let value = serde_json::from_str(row.get("content_json"))?;
                let (value, refs) = super::codec::upgrade_v1(&mut tx, value).await?;
                let previous: Vec<(String, String)> =
                    sqlx::query_as("SELECT slot,hash FROM message_blob_refs WHERE message_id=?")
                        .bind(row.get::<String, _>("message_id"))
                        .fetch_all(&source)
                        .await?;
                ensure!(
                    previous.iter().all(|reference| refs.contains(reference)),
                    "legacy message references disagree with its content"
                );
                sqlx::query("INSERT INTO messages(seq,message_id,epoch,run_id,role,source_kind,source_id,injected_by,integrity,content_codec,format_version,content_json,recorded_at,commit_seq) VALUES(?,?,?,?,?,?,?,?,?,'rig.message',2,?,?,?)")
                    .bind(row.get::<i64,_>("seq")).bind(row.get::<String,_>("message_id")).bind(row.get::<i64,_>("epoch")).bind(row.get::<Option<String>,_>("run_id"))
                    .bind(row.get::<String,_>("role")).bind(row.get::<String,_>("source_kind")).bind(row.get::<String,_>("source_id")).bind(row.get::<Option<String>,_>("injected_by")).bind(row.get::<String,_>("integrity"))
                    .bind(serde_json::to_string(&value)?).bind(row.get::<String,_>("recorded_at")).bind(row.get::<i64,_>("commit_seq")).execute(&mut *tx).await?;
                for (slot, file) in refs {
                    sqlx::query("INSERT INTO message_file_refs VALUES(?,?,?)")
                        .bind(row.get::<String, _>("message_id"))
                        .bind(slot)
                        .bind(file)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            continue;
        }
        let name = match old.as_str() {
            "resource_links" => "file_links",
            _ => old.as_str(),
        };
        ensure!(
            old.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "invalid legacy table name"
        );
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type='table' AND name=?)",
        )
        .bind(name)
        .fetch_one(&mut *tx)
        .await?;
        ensure!(exists, "unsupported legacy table {old}");
        let columns = sqlx::query(sqlx::AssertSqlSafe(format!(
            "PRAGMA previous.table_info(\"{old}\")"
        )))
        .fetch_all(&mut *tx)
        .await?;
        let select = columns
            .iter()
            .map(|r| {
                let column: String = r.get("name");
                if old == "session_meta" && column == "schema_version" {
                    schema::VERSION.to_string()
                } else {
                    format!("\"{}\"", column.replace('"', "\"\""))
                }
            })
            .collect::<Vec<_>>()
            .join(",");
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO main.\"{name}\" SELECT {select} FROM previous.\"{old}\""
        )))
        .execute(&mut *tx)
        .await?;
    }
    source.close().await;
    tx.commit().await?;
    drop(connection);
    schema::validate(&target, session).await?;
    super::maintenance::verify(&target).await?;
    let messages: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM messages")
        .fetch_one(&target)
        .await?;
    let commits: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM commits")
        .fetch_one(&target)
        .await?;
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&target)
        .await?;
    target.close().await;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&prepared)?
        .sync_all()?;
    tokio::fs::rename(&prepared, path).await?;
    super::files::sync_directory(store.root())?;
    let report = MigrationReport {
        session_id: session.into(),
        backup,
        messages: messages as usize,
        commits: commits as usize,
        archived_records: 0,
        archived_encodings: 0,
    };
    tokio::fs::write(
        path.with_extension("migration.json"),
        serde_json::to_vec_pretty(&report)?,
    )
    .await?;
    Ok(report)
}
