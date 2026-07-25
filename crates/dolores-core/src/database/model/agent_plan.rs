use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::fmt::{Display, Formatter};

use crate::database::model::Table;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentPlanItemStatus {
    Pending,
    InProgress,
    Completed,
}

impl Display for AgentPlanItemStatus {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AgentPlanItem {
    pub step: String,
    pub status: AgentPlanItemStatus,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AgentPlanData {
    pub session_id: String,
    pub version: i64,
    pub explanation: Option<String>,
    pub items: Vec<AgentPlanItem>,
    pub updated_at: DateTime<Utc>,
}

impl Table for AgentPlanData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "agent_plan"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS agent_plan (
                session_id TEXT PRIMARY KEY NOT NULL,
                version INTEGER NOT NULL,
                explanation TEXT,
                items_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        sqlx::query(
            r#"
            INSERT INTO agent_plan (session_id, version, explanation, items_json, updated_at)
            VALUES (?, ?, ?, ?, ?)
            ON CONFLICT(session_id) DO UPDATE SET
                version = excluded.version,
                explanation = excluded.explanation,
                items_json = excluded.items_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&self.session_id)
        .bind(self.version)
        .bind(&self.explanation)
        .bind(serde_json::to_string(&self.items)?)
        .bind(self.updated_at.to_rfc3339())
        .execute(pool)
        .await?;
        Ok(self.session_id.clone())
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        let row = sqlx::query(
            "SELECT session_id, version, explanation, items_json, updated_at FROM agent_plan WHERE session_id = ?",
        ).bind(id).fetch_one(pool).await?;
        row_to_agent_plan(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM agent_plan WHERE session_id = ?")
            .bind(&self.session_id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub(crate) fn row_to_agent_plan(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<AgentPlanData> {
    let items_json: String = row.try_get("items_json")?;
    Ok(AgentPlanData {
        session_id: row.try_get("session_id")?,
        version: row.try_get("version")?,
        explanation: row.try_get("explanation")?,
        items: serde_json::from_str(&items_json)?,
        updated_at: row.try_get::<String, _>("updated_at")?.parse()?,
    })
}
