use crate::database::model::Table;
use crate::storage::conversation::legacy_codec::migrate_rig_041_user_content_value;
use chrono::{DateTime, Utc};
use rig_core::message::UserContent;
use serde::{Deserialize, Serialize};
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::fmt::Display;

pub const USER_INPUT_PENDING_TABLE_NAME: &str = "user_input_pending";
pub const USER_INPUT_PENDING_SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS user_input_pending (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    message_json TEXT NOT NULL,
    create_at TEXT NOT NULL
);
"#;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct UserInputPendingData {
    pub id: i64,
    pub session_id: String,
    pub message: Vec<UserContent>,
    pub create_at: DateTime<Utc>,
}

impl UserInputPendingData {
    pub fn new(session_id: impl Into<String>, message: Vec<UserContent>) -> Self {
        Self {
            id: 0,
            session_id: session_id.into(),
            message,
            create_at: Utc::now(),
        }
    }
}

impl Table for UserInputPendingData {
    type PrimaryKey = i64;

    fn table_name() -> &'static str {
        USER_INPUT_PENDING_TABLE_NAME
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(USER_INPUT_PENDING_SCHEMA_SQL)
            .execute(pool)
            .await?;
        sqlx::query(
            r#"
            CREATE INDEX IF NOT EXISTS idx_user_input_pending_session_create
            ON user_input_pending(session_id, create_at, id)
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        let id_param = if self.id == 0 { None } else { Some(self.id) };
        let id: i64 = sqlx::query_scalar(
            r#"
            INSERT INTO user_input_pending (id, session_id, message_json, create_at)
            VALUES (?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                session_id = excluded.session_id,
                message_json = excluded.message_json,
                create_at = excluded.create_at
            RETURNING id
            "#,
        )
        .bind(id_param)
        .bind(&self.session_id)
        .bind(serde_json::to_string(&self.message)?)
        .bind(self.create_at.to_rfc3339())
        .fetch_one(pool)
        .await?;
        Ok(id)
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        let row = sqlx::query(
            r#"
            SELECT id, session_id, message_json, create_at
            FROM user_input_pending
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        row_to_user_input_pending(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        if self.id == 0 {
            anyhow::bail!("pending user input id must be set to delete");
        }
        sqlx::query("DELETE FROM user_input_pending WHERE id = ?")
            .bind(self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub fn row_to_user_input_pending(
    row: sqlx::sqlite::SqliteRow,
) -> anyhow::Result<UserInputPendingData> {
    let message_json: String = row.try_get("message_json")?;
    let mut message_value = serde_json::from_str(&message_json)?;
    migrate_rig_041_user_content_value(&mut message_value);
    let message = serde_json::from_value(message_value)?;
    let create_at = row
        .try_get::<String, _>("create_at")?
        .parse()
        .unwrap_or_else(|_| Utc::now());
    Ok(UserInputPendingData {
        id: row.try_get::<i64, _>("id").unwrap_or_default().max(0),
        session_id: row.try_get("session_id").unwrap_or_default(),
        message,
        create_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;

    async fn test_pool(path: &std::path::Path) -> SqlitePool {
        let pool = open_sqlite_pool(&path.join("data.sqlite")).await.unwrap();
        UserInputPendingData::create_schema(&pool).await.unwrap();
        pool
    }

    fn sample(session_id: &str, text: &str) -> UserInputPendingData {
        UserInputPendingData::new(session_id, vec![UserContent::text(text)])
    }

    #[tokio::test]
    async fn upsert_and_find_by_id_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let id = sample("session-1", "hello").upsert(&pool).await.unwrap();
        let loaded = UserInputPendingData::find_by_id(&pool, &id).await.unwrap();

        assert_eq!(loaded.id, id);
        assert_eq!(loaded.session_id, "session-1");
        assert_eq!(loaded.message, vec![UserContent::text("hello")]);
    }

    #[tokio::test]
    async fn delete_removes_pending_input() {
        let tmp = tempfile::tempdir().unwrap();
        let pool = test_pool(tmp.path()).await;
        let mut row = sample("session-1", "hello");
        row.id = row.upsert(&pool).await.unwrap();
        row.delete(&pool).await.unwrap();

        let result = UserInputPendingData::find_by_id(&pool, &row.id).await;
        assert!(result.is_err());
    }
}
