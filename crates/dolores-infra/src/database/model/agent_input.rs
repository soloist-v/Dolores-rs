use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::fmt::{Display, Formatter};

use crate::database::model::Table;

pub const AGENT_INPUT_REQUEST_TABLE_NAME: &str = "agent_input_request";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AgentInputOption {
    pub label: String,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AgentInputQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<AgentInputOption>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentInputRequestStatus {
    Pending,
    Answered,
    Canceled,
    Expired,
    Interrupted,
}

impl AgentInputRequestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Answered => "answered",
            Self::Canceled => "canceled",
            Self::Expired => "expired",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn is_terminal(self) -> bool {
        self != Self::Pending
    }
}

impl Display for AgentInputRequestStatus {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl TryFrom<&str> for AgentInputRequestStatus {
    type Error = anyhow::Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "pending" => Ok(Self::Pending),
            "answered" => Ok(Self::Answered),
            "canceled" => Ok(Self::Canceled),
            "expired" => Ok(Self::Expired),
            "interrupted" => Ok(Self::Interrupted),
            _ => anyhow::bail!("unknown agent input request status: {value}"),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct AgentInputRequestData {
    pub id: String,
    pub session_id: String,
    pub run_id: String,
    pub tool_call_id: String,
    #[serde(default)]
    pub invocation_id: String,
    pub questions: Vec<AgentInputQuestion>,
    pub answer: Option<Value>,
    pub status: AgentInputRequestStatus,
    pub created_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl AgentInputRequestData {
    pub fn new(
        session_id: impl Into<String>,
        run_id: impl Into<String>,
        tool_call_id: impl Into<String>,
        questions: Vec<AgentInputQuestion>,
        expires_at: Option<DateTime<Utc>>,
    ) -> Self {
        Self {
            id: uuid::Uuid::now_v7().to_string(),
            session_id: session_id.into(),
            run_id: run_id.into(),
            tool_call_id: tool_call_id.into(),
            invocation_id: String::new(),
            questions,
            answer: None,
            status: AgentInputRequestStatus::Pending,
            created_at: Utc::now(),
            resolved_at: None,
            expires_at,
        }
    }
}

impl Table for AgentInputRequestData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        AGENT_INPUT_REQUEST_TABLE_NAME
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS agent_input_request (
                id TEXT PRIMARY KEY NOT NULL,
                session_id TEXT NOT NULL,
                run_id TEXT NOT NULL,
                tool_call_id TEXT NOT NULL,
                invocation_id TEXT NOT NULL DEFAULT '',
                questions_json TEXT NOT NULL,
                answer_json TEXT,
                status TEXT NOT NULL CHECK (
                    status IN ('pending', 'answered', 'canceled', 'expired', 'interrupted')
                ),
                created_at TEXT NOT NULL,
                resolved_at TEXT,
                expires_at TEXT
            )
            "#,
        )
        .execute(pool)
        .await?;
        let columns = sqlx::query("PRAGMA table_info(agent_input_request)")
            .fetch_all(pool)
            .await?;
        if !columns
            .iter()
            .any(|column| column.get::<&str, _>("name") == "invocation_id")
        {
            sqlx::query(
                "ALTER TABLE agent_input_request ADD COLUMN invocation_id TEXT NOT NULL DEFAULT ''",
            )
            .execute(pool)
            .await?;
        }
        sqlx::query(
            r#"
            CREATE INDEX IF NOT EXISTS idx_agent_input_request_session_status
            ON agent_input_request(session_id, status, created_at, id)
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        sqlx::query(
            r#"
            INSERT INTO agent_input_request (
                id, session_id, run_id, tool_call_id, invocation_id, questions_json, answer_json,
                status, created_at, resolved_at, expires_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                session_id = excluded.session_id,
                run_id = excluded.run_id,
                tool_call_id = excluded.tool_call_id,
                invocation_id = excluded.invocation_id,
                questions_json = excluded.questions_json,
                answer_json = excluded.answer_json,
                status = excluded.status,
                created_at = excluded.created_at,
                resolved_at = excluded.resolved_at,
                expires_at = excluded.expires_at
            "#,
        )
        .bind(&self.id)
        .bind(&self.session_id)
        .bind(&self.run_id)
        .bind(&self.tool_call_id)
        .bind(&self.invocation_id)
        .bind(serde_json::to_string(&self.questions)?)
        .bind(
            self.answer
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        )
        .bind(self.status.as_str())
        .bind(self.created_at.to_rfc3339())
        .bind(self.resolved_at.map(|value| value.to_rfc3339()))
        .bind(self.expires_at.map(|value| value.to_rfc3339()))
        .execute(pool)
        .await?;
        Ok(self.id.clone())
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        let row = sqlx::query(
            r#"
            SELECT id, session_id, run_id, tool_call_id, invocation_id, questions_json, answer_json,
                   status, created_at, resolved_at, expires_at
            FROM agent_input_request
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        row_to_agent_input_request(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM agent_input_request WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub(crate) fn row_to_agent_input_request(
    row: sqlx::sqlite::SqliteRow,
) -> anyhow::Result<AgentInputRequestData> {
    let questions_json: String = row.try_get("questions_json")?;
    let answer_json: Option<String> = row.try_get("answer_json")?;
    let status: String = row.try_get("status")?;
    Ok(AgentInputRequestData {
        id: row.try_get("id")?,
        session_id: row.try_get("session_id")?,
        run_id: row.try_get("run_id")?,
        tool_call_id: row.try_get("tool_call_id")?,
        invocation_id: row.try_get("invocation_id")?,
        questions: serde_json::from_str(&questions_json)?,
        answer: answer_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        status: AgentInputRequestStatus::try_from(status.as_str())?,
        created_at: row.try_get::<String, _>("created_at")?.parse()?,
        resolved_at: row
            .try_get::<Option<String>, _>("resolved_at")?
            .map(|value| value.parse())
            .transpose()?,
        expires_at: row
            .try_get::<Option<String>, _>("expires_at")?
            .map(|value| value.parse())
            .transpose()?,
    })
}
