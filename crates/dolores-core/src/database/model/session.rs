use super::workspace::WorkspaceKind;
use crate::database::model::{DefaultModelIdx, Table};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::fmt::Display;
use std::str::FromStr;
use strum::{AsRefStr, EnumString};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SessionData {
    // 会话id == Any Agent ID
    pub id: String,
    // 会话名称
    pub name: String,
    // agent的种类
    pub agent_kind: AgentKind,
    // 当前回话是由哪个父回话创建的， None表示是用户创建的
    pub parent_id: Option<String>,
    // 为了实现每个回话都有自己的模型，默认模型只对新建回话生效
    pub current_model_id: Option<String>,
    // 会话的工作目录
    pub workspace_path: String,
    // 会话的工作目录的类型
    pub workspace_kind: WorkspaceKind,
    // 会话数据所在的目录
    pub session_dir: String,
    // 会话当前的状态
    pub status: SessionStatus,
    // 会话的额外数据
    pub metadata: Value,
    // 对话历史记录的sqlite路径，用存储、搜索、恢复Agent的历史对话数据
    pub conversation_path: String,
    // 会话的创建时间
    pub created_at: chrono::DateTime<chrono::Utc>,
    // 会话的最后更新时间
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl SessionData {
    pub fn model_idx(&self) -> DefaultModelIdx {
        match self.agent_kind {
            AgentKind::Main => DefaultModelIdx::Main,
            AgentKind::Sub => DefaultModelIdx::Sub,
            AgentKind::Recovery => DefaultModelIdx::Recovery,
        }
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, AsRefStr, EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum AgentKind {
    #[default]
    Main,
    Sub,
    Recovery,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, AsRefStr, EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SessionStatus {
    #[default]
    Ready,
    Running,
    Completed,
    Error,
    Stopped,
    Interrupted,
    Shutdown,
    Unknown,
}

impl Table for SessionData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "sessions"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                agent_kind TEXT NOT NULL,
                parent_id TEXT,
                current_model_id TEXT NOT NULL DEFAULT '',
                workspace_path TEXT NOT NULL DEFAULT '',
                workspace_kind TEXT NOT NULL DEFAULT 'managed',
                session_dir TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL,
                metadata_json TEXT NOT NULL DEFAULT '{}',
                conversation_path TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL DEFAULT ''
            );
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        sqlx::query(
            r#"
            INSERT INTO sessions
                (id, name, agent_kind, parent_id, current_model_id, workspace_path, workspace_kind,
                 session_dir, status, metadata_json, conversation_path, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                agent_kind = excluded.agent_kind,
                parent_id = excluded.parent_id,
                current_model_id = excluded.current_model_id,
                workspace_path = excluded.workspace_path,
                workspace_kind = excluded.workspace_kind,
                session_dir = excluded.session_dir,
                status = excluded.status,
                metadata_json = excluded.metadata_json,
                conversation_path = excluded.conversation_path,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&self.id)
        .bind(&self.name)
        .bind(self.agent_kind.as_ref())
        .bind(&self.parent_id)
        .bind(&self.current_model_id)
        .bind(&self.workspace_path)
        .bind(self.workspace_kind.as_str())
        .bind(&self.session_dir)
        .bind(self.status.as_ref())
        .bind(serde_json::to_string(&self.metadata)?)
        .bind(&self.conversation_path)
        .bind(&self.created_at)
        .bind(&self.updated_at)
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
            SELECT id, name, agent_kind, parent_id, current_model_id, workspace_path, workspace_kind,
                   session_dir, status, metadata_json, conversation_path, created_at, updated_at
            FROM sessions
            WHERE id = ?
            "#,
        )
            .bind(id)
            .fetch_one(pool)
            .await?;
        row_to_session(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub(crate) fn row_to_session(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<SessionData> {
    let metadata_json: String = row
        .try_get("metadata_json")
        .unwrap_or_else(|_| "{}".to_string());
    Ok(SessionData {
        id: row.get("id"),
        name: row.try_get("name").unwrap_or_default(),
        agent_kind: AgentKind::from_str(
            &row.try_get::<String, _>("agent_kind")
                .unwrap_or_else(|_| "main".to_string()),
        )?,
        parent_id: row.try_get::<Option<String>, _>("parent_id").ok().flatten(),
        current_model_id: row.try_get("current_model_id").unwrap_or_default(),
        workspace_path: row.try_get("workspace_path").unwrap_or_default(),
        workspace_kind: WorkspaceKind::from_str(
            &row.try_get::<String, _>("workspace_kind")
                .unwrap_or_else(|_| "managed".to_string()),
        ),
        session_dir: row.try_get("session_dir").unwrap_or_default(),
        status: SessionStatus::from_str(&row.try_get::<String, _>("status").unwrap_or_default())?,
        metadata: serde_json::from_str(&metadata_json)
            .unwrap_or_else(|_| Value::Object(Default::default())),
        conversation_path: row.try_get("conversation_path").unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_default(),
        updated_at: row.try_get("updated_at").unwrap_or_default(),
    })
}
