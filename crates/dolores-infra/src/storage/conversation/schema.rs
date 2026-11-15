use anyhow::{Result, bail, ensure};
use sqlx::{Row, SqlitePool};

pub const VERSION: i64 = 6;
pub const SQL: &str = include_str!("schema.sql");
/// The description is extracted from the actual executable DDL.
pub fn messages_schema_sql() -> &'static str {
    let start = SQL.find("CREATE TABLE messages (").expect("messages DDL");
    let end = start + SQL[start..].find("\n);").expect("messages DDL terminator") + 3;
    &SQL[start..end]
}

pub async fn version(pool: &SqlitePool) -> Result<i64> {
    Ok(sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await?)
}
pub async fn initialize(pool: &SqlitePool, session_id: &str) -> Result<()> {
    let current = version(pool).await?;
    if current == VERSION {
        return validate(pool, session_id).await;
    }
    let tables: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_one(pool)
    .await?;
    ensure!(
        tables == 0,
        "legacy conversation requires explicit migration before writing"
    );
    let mut tx = pool.begin().await?;
    sqlx::raw_sql(SQL).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO context_epochs VALUES(0,NULL,NULL,'initial','[]',NULL,?)")
        .bind(chrono::Utc::now().to_rfc3339())
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO session_meta(singleton,session_id,store_generation,schema_version,current_epoch) VALUES(1,?,?,?,0)").bind(session_id).bind(uuid::Uuid::now_v7().to_string()).bind(VERSION).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn validate(pool: &SqlitePool, session_id: &str) -> Result<()> {
    let version = version(pool).await?;
    ensure!(
        version == VERSION,
        "unsupported conversation schema {version}, expected {VERSION}"
    );
    let row = sqlx::query("SELECT session_id,schema_version FROM session_meta WHERE singleton=1")
        .fetch_one(pool)
        .await?;
    ensure!(
        row.get::<String, _>("session_id") == session_id,
        "conversation belongs to another session"
    );
    ensure!(
        row.get::<i64, _>("schema_version") == VERSION,
        "conversation schema header is inconsistent"
    );
    Ok(())
}
pub async fn current_epoch(pool: &SqlitePool) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT current_epoch FROM session_meta WHERE singleton=1")
            .fetch_one(pool)
            .await?,
    )
}
pub async fn ensure_epoch(
    connection: &mut sqlx::SqliteConnection,
    epoch: i64,
    reason: &str,
) -> Result<()> {
    if epoch < 0 {
        bail!("negative context epoch");
    }
    sqlx::query("INSERT OR IGNORE INTO context_epochs(epoch,reason,seed_json,recorded_at) VALUES(?,?,'[]',?)").bind(epoch).bind(reason).bind(chrono::Utc::now().to_rfc3339()).execute(connection).await?;
    Ok(())
}

/// v4 only adds coordination metadata; immutable dialogue rows are untouched.
pub(crate) async fn upgrade_cooperation(pool: &SqlitePool) -> Result<()> {
    ensure!(
        version(pool).await? == 3,
        "coordination migration requires schema v3"
    );
    let mut tx = pool.begin().await?;
    sqlx::raw_sql(include_str!("cooperation.sql"))
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE session_meta SET schema_version=4")
        .execute(&mut *tx)
        .await?;
    sqlx::query("PRAGMA user_version=4")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// v5 adds controlled file mutation evidence without changing dialogue rows.
pub(crate) async fn upgrade_file_changes(pool: &SqlitePool) -> Result<()> {
    ensure!(
        version(pool).await? == 4,
        "file mutation migration requires schema v4"
    );
    let mut tx = pool.begin().await?;
    sqlx::raw_sql(include_str!("file_changes.sql"))
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE session_meta SET schema_version=5")
        .execute(&mut *tx)
        .await?;
    sqlx::query("PRAGMA user_version=5")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn upgrade_input_documents(pool: &SqlitePool) -> Result<()> {
    ensure!(
        version(pool).await? == 5,
        "input migration requires schema v5"
    );
    let mut tx = pool.begin().await?;
    sqlx::raw_sql(include_str!("input.sql"))
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE session_meta SET schema_version=6")
        .execute(&mut *tx)
        .await?;
    sqlx::query("PRAGMA user_version=6")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
