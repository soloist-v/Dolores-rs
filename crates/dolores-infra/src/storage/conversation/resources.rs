//! File catalog access. All bytes live in FileStore, never in SQLite.
use super::files::FileStore;
use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{Row, SqliteConnection, SqlitePool};

pub(crate) async fn put(connection: &mut SqliteConnection, bytes: &[u8]) -> Result<String> {
    put_typed(connection, bytes, "application/octet-stream").await
}
pub(crate) async fn put_typed(
    connection: &mut SqliteConnection,
    bytes: &[u8],
    mime: &str,
) -> Result<String> {
    let mime = crate::input::detect_image_mime(bytes).unwrap_or(mime);
    let store = FileStore::for_connection(connection).await?;
    let id = store.publish(bytes)?;
    sqlx::query("INSERT INTO files(file_id,media_type,byte_length,relative_path,created_at) VALUES(?,?,?,?,?) ON CONFLICT(file_id) DO NOTHING")
        .bind(&id).bind(mime).bind(i64::try_from(bytes.len())?).bind(FileStore::relative(&id)?).bind(chrono::Utc::now().to_rfc3339()).execute(&mut *connection).await?;
    let existing: (i64, String) =
        sqlx::query_as("SELECT byte_length,relative_path FROM files WHERE file_id=?")
            .bind(&id)
            .fetch_one(&mut *connection)
            .await?;
    ensure!(
        existing.0 == bytes.len() as i64 && existing.1 == FileStore::relative(&id)?,
        "file catalog disagrees with published bytes"
    );
    Ok(id)
}
pub(crate) async fn put_json<T: Serialize + ?Sized>(
    connection: &mut SqliteConnection,
    value: &T,
) -> Result<String> {
    put_typed(connection, &serde_json::to_vec(value)?, "application/json").await
}
pub async fn link(connection: &mut SqliteConnection, owner: &str, dependency: &str) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO file_links VALUES(?,?)")
        .bind(owner)
        .bind(dependency)
        .execute(connection)
        .await?;
    Ok(())
}
pub async fn path_on(connection: &mut SqliteConnection, id: &str) -> Result<std::path::PathBuf> {
    let relative: String = sqlx::query_scalar("SELECT relative_path FROM files WHERE file_id=?")
        .bind(id)
        .fetch_one(&mut *connection)
        .await?;
    ensure!(
        relative == FileStore::relative(id)?,
        "invalid stored file path"
    );
    FileStore::for_connection(connection).await?.path(id)
}
pub async fn get_on(connection: &mut SqliteConnection, id: &str) -> Result<Vec<u8>> {
    let row = sqlx::query("SELECT byte_length,relative_path FROM files WHERE file_id=?")
        .bind(id)
        .fetch_one(&mut *connection)
        .await?;
    ensure!(
        row.get::<String, _>("relative_path") == FileStore::relative(id)?,
        "invalid stored file path"
    );
    FileStore::for_connection(connection)
        .await?
        .read(id, u64::try_from(row.get::<i64, _>("byte_length"))?)
}
pub async fn get(pool: &SqlitePool, id: &str) -> Result<Vec<u8>> {
    get_on(&mut *pool.acquire().await?, id).await
}
pub async fn json_on<T: DeserializeOwned>(
    connection: &mut SqliteConnection,
    id: &str,
) -> Result<T> {
    Ok(serde_json::from_slice(&get_on(connection, id).await?)?)
}
pub async fn json<T: DeserializeOwned>(pool: &SqlitePool, id: &str) -> Result<T> {
    json_on(&mut *pool.acquire().await?, id).await
}
pub async fn public_resource(pool: &SqlitePool, id: &str) -> Result<(String, Vec<u8>)> {
    FileStore::relative(id)?;
    let mut connection = pool.acquire().await?;
    let mime: Option<String> =
        sqlx::query_scalar("SELECT mime_type FROM tool_icons WHERE blob_hash=? LIMIT 1")
            .bind(id)
            .fetch_optional(&mut *connection)
            .await?;
    let referenced: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM message_file_refs WHERE file_id=? AND slot LIKE '%/data')",
    )
    .bind(id)
    .fetch_one(&mut *connection)
    .await?;
    ensure!(
        mime.is_some() || referenced,
        "file is not a public conversation attachment"
    );
    let mime = match mime {
        Some(mime) => mime,
        None => {
            sqlx::query_scalar("SELECT media_type FROM files WHERE file_id=?")
                .bind(id)
                .fetch_one(&mut *connection)
                .await?
        }
    };
    Ok((mime, get_on(&mut connection, id).await?))
}
