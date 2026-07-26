use super::{DEFAULT_PROJECT_ID, project::ProjectData, workspace::WorkspaceKind};
use crate::database::crud::ensure_column;
use crate::database::model::Table;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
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
    #[serde(default)]
    pub project_id: Option<String>,
    // 会话的工作目录
    pub workspace_path: String,
    // 会话的工作目录的类型
    pub workspace_kind: WorkspaceKind,
    // 会话数据所在的目录
    pub session_dir: String,
    // 会话当前的状态
    pub status: SessionStatus,
    // 会话的额外数据，比如存储
    pub extra_data: SessionExtraData,
    // 对话历史记录的sqlite路径，用存储、搜索、恢复Agent的历史对话数据
    pub conversation_path: String,
    // 会话的创建时间
    pub created_at: chrono::DateTime<chrono::Utc>,
    // 会话的最后更新时间
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct SessionExtraData {
    #[serde(default = "empty_json_object")]
    pub model_additional_params: Value,
    #[serde(flatten)]
    pub additional: Map<String, Value>,
}

fn empty_json_object() -> Value {
    Value::Object(Map::new())
}

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    AsRefStr,
    EnumString,
    PartialOrd,
    Ord,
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

impl SessionData {
    pub(crate) async fn exists_in(
        connection: &mut sqlx::SqliteConnection,
        session_id: &str,
    ) -> anyhow::Result<bool> {
        Ok(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sessions WHERE id = ?")
                .bind(session_id)
                .fetch_one(connection)
                .await?
                > 0,
        )
    }

    pub(crate) async fn upsert_in(
        &self,
        connection: &mut sqlx::SqliteConnection,
    ) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            INSERT INTO sessions
                (id, name, agent_kind, parent_id, current_model_id, project_id, workspace_path, workspace_kind,
                 session_dir, status, metadata_json, conversation_path, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                agent_kind = excluded.agent_kind,
                parent_id = excluded.parent_id,
                current_model_id = excluded.current_model_id,
                project_id = excluded.project_id,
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
        .bind(&self.project_id)
        .bind(&self.workspace_path)
        .bind(self.workspace_kind.as_str())
        .bind(&self.session_dir)
        .bind(self.status.as_ref())
        .bind(serde_json::to_string(&self.extra_data)?)
        .bind(&self.conversation_path)
        .bind(&self.created_at)
        .bind(&self.updated_at)
        .execute(connection)
        .await?;
        Ok(())
    }

    pub(crate) async fn delete_in(
        connection: &mut sqlx::SqliteConnection,
        session_id: &str,
    ) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(session_id)
            .execute(connection)
            .await?;
        Ok(())
    }
}

impl Table for SessionData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "sessions"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        ProjectData::create_schema(pool).await?;
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                agent_kind TEXT NOT NULL,
                parent_id TEXT,
                current_model_id TEXT,
                project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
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
        ensure_column(
            pool,
            "sessions",
            "project_id",
            "TEXT REFERENCES projects(id) ON DELETE SET NULL",
        )
        .await?;
        sqlx::query("UPDATE sessions SET project_id = ? WHERE project_id IS NULL")
            .bind(DEFAULT_PROJECT_ID)
            .execute(pool)
            .await?;
        sqlx::query(
            r#"
            CREATE INDEX IF NOT EXISTS idx_sessions_project_updated
            ON sessions(project_id, updated_at DESC, id)
            WHERE project_id IS NOT NULL
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        let mut tx = pool.begin().await?;
        self.upsert_in(&mut tx).await?;
        tx.commit().await?;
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
            SELECT id, name, agent_kind, parent_id, current_model_id, project_id, workspace_path, workspace_kind,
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
        let mut transaction = pool.begin().await?;
        Self::delete_in(&mut transaction, &self.id).await?;
        transaction.commit().await?;
        Ok(())
    }
}

pub fn row_to_session(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<SessionData> {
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
        project_id: row.try_get("project_id").unwrap_or_default(),
        workspace_path: row.try_get("workspace_path").unwrap_or_default(),
        workspace_kind: WorkspaceKind::from_str(
            &row.try_get::<String, _>("workspace_kind")
                .unwrap_or_else(|_| "managed".to_string()),
        ),
        session_dir: row.try_get("session_dir").unwrap_or_default(),
        status: SessionStatus::from_str(&row.try_get::<String, _>("status").unwrap_or_default())?,
        extra_data: serde_json::from_str(&metadata_json).unwrap_or_default(),
        conversation_path: row.try_get("conversation_path").unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_default(),
        updated_at: row.try_get("updated_at").unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::ProjectData;

    #[test]
    fn extra_data_deserializes_legacy_empty_metadata() {
        let extra_data: SessionExtraData = serde_json::from_str("{}").unwrap();

        assert_eq!(extra_data.model_additional_params, empty_json_object());
        assert!(extra_data.additional.is_empty());
    }

    #[test]
    fn extra_data_preserves_unknown_metadata_fields() {
        let extra_data: SessionExtraData = serde_json::from_value(serde_json::json!({
            "model_additional_params": { "reasoning": { "effort": "high" } },
            "custom_key": { "enabled": true }
        }))
        .unwrap();

        assert_eq!(
            extra_data.model_additional_params["reasoning"]["effort"],
            "high"
        );
        assert_eq!(
            extra_data.additional.get("custom_key"),
            Some(&serde_json::json!({ "enabled": true }))
        );

        let serialized = serde_json::to_value(extra_data).unwrap();
        assert_eq!(serialized["custom_key"]["enabled"], true);
    }

    #[tokio::test]
    async fn create_schema_adds_project_id_to_existing_session_tables() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("data.sqlite"))
            .await
            .unwrap();
        sqlx::query(
            r#"
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                agent_kind TEXT NOT NULL,
                parent_id TEXT,
                current_model_id TEXT,
                workspace_path TEXT NOT NULL DEFAULT '',
                workspace_kind TEXT NOT NULL DEFAULT 'managed',
                session_dir TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL,
                metadata_json TEXT NOT NULL DEFAULT '{}',
                conversation_path TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL DEFAULT ''
            )
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        SessionData::create_schema(&pool).await.unwrap();
        let columns = sqlx::query("PRAGMA table_info(sessions)")
            .fetch_all(&pool)
            .await
            .unwrap();

        assert!(columns.iter().any(|row| {
            row.try_get::<String, _>("name")
                .is_ok_and(|name| name == "project_id")
        }));
    }

    #[tokio::test]
    async fn project_deletion_only_clears_the_session_relationship() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("data.sqlite"))
            .await
            .unwrap();
        SessionData::create_schema(&pool).await.unwrap();
        let now = chrono::Utc::now();
        let project = ProjectData {
            id: "project-1".to_string(),
            name: "Dolores".to_string(),
            root_path: Some("D:/Workspace/Dolores".to_string()),
            extra_data: Map::new(),
            created_at: now,
            updated_at: now,
        };
        project.upsert(&pool).await.unwrap();
        let session = SessionData {
            id: "session-1".to_string(),
            name: "Worktree task".to_string(),
            agent_kind: AgentKind::Main,
            parent_id: None,
            current_model_id: None,
            project_id: Some(project.id.clone()),
            workspace_path: "D:/Worktrees/dolores-feature".to_string(),
            workspace_kind: WorkspaceKind::External,
            session_dir: String::new(),
            status: SessionStatus::Ready,
            extra_data: SessionExtraData::default(),
            conversation_path: String::new(),
            created_at: now,
            updated_at: now,
        };
        session.upsert(&pool).await.unwrap();

        project.delete(&pool).await.unwrap();
        let loaded = SessionData::find_by_id(&pool, "session-1").await.unwrap();

        assert_eq!(loaded.project_id, None);
        assert_eq!(loaded.workspace_path, "D:/Worktrees/dolores-feature");
    }
}
