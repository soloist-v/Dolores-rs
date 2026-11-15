use super::{DEFAULT_PROJECT_ID, project::ProjectData, workspace::WorkspaceKind};
use crate::agent::usage::Usage;
use crate::database::model::Table;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{AssertSqlSafe, Connection, Encode, Row, Sqlite, SqlitePool, Type};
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
    #[serde(default = "default_project_id")]
    pub project_id: String,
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
    #[serde(default)]
    pub latest_usage_json: Option<Usage>,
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

fn default_project_id() -> String {
    DEFAULT_PROJECT_ID.to_string()
}

const CREATE_SESSIONS_TABLE_SQL: &str = r#"
    CREATE TABLE IF NOT EXISTS sessions (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL DEFAULT '',
        agent_kind TEXT NOT NULL,
        parent_id TEXT,
        current_model_id TEXT,
        project_id TEXT NOT NULL DEFAULT 'default' REFERENCES projects(id) ON DELETE SET DEFAULT,
        workspace_path TEXT NOT NULL DEFAULT '',
        workspace_kind TEXT NOT NULL DEFAULT 'managed',
        session_dir TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL,
        metadata_json TEXT NOT NULL DEFAULT '{}',
        conversation_path TEXT NOT NULL DEFAULT '',
        latest_usage_json TEXT,
        created_at TEXT NOT NULL DEFAULT '',
        updated_at TEXT NOT NULL DEFAULT ''
    )
"#;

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
    pub async fn update_latest_usage_json(
        pool: &SqlitePool,
        session_id: &str,
        usage: &Usage,
    ) -> anyhow::Result<()> {
        let result = sqlx::query(
            r#"
            UPDATE sessions
            SET latest_usage_json = ?
            WHERE id = ?
            "#,
        )
        .bind(serde_json::to_string(usage)?)
        .bind(session_id)
        .execute(pool)
        .await?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "session not found while updating latest usage: {session_id}"
        );
        Ok(())
    }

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
                 session_dir, status, metadata_json, conversation_path, latest_usage_json, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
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
                latest_usage_json = excluded.latest_usage_json,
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
        .bind(
            self.latest_usage_json
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        )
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
        sqlx::query("CREATE TABLE IF NOT EXISTS session_creation_intents(command_key TEXT PRIMARY KEY,fingerprint TEXT NOT NULL,session_id TEXT NOT NULL UNIQUE,input_json TEXT NOT NULL,plan_json TEXT,phase TEXT NOT NULL)").execute(pool).await?;
        ProjectData::create_schema(pool).await?;
        sqlx::query(CREATE_SESSIONS_TABLE_SQL).execute(pool).await?;
        migrate_latest_usage_json(pool).await?;
        migrate_project_id_to_required(pool).await?;
        sqlx::query(
            r#"
            CREATE INDEX IF NOT EXISTS idx_sessions_project_updated
            ON sessions(project_id, updated_at DESC, id)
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
                   session_dir, status, metadata_json, conversation_path, latest_usage_json, created_at, updated_at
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
        project_id: row.try_get("project_id")?,
        workspace_path: row.try_get("workspace_path").unwrap_or_default(),
        workspace_kind: WorkspaceKind::from_str(
            &row.try_get::<String, _>("workspace_kind")
                .unwrap_or_else(|_| "managed".to_string()),
        ),
        session_dir: row.try_get("session_dir").unwrap_or_default(),
        status: SessionStatus::from_str(&row.try_get::<String, _>("status").unwrap_or_default())?,
        extra_data: serde_json::from_str(&metadata_json).unwrap_or_default(),
        conversation_path: row.try_get("conversation_path").unwrap_or_default(),
        latest_usage_json: row
            .try_get::<Option<String>, _>("latest_usage_json")
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str(&value).ok()),
        created_at: row.try_get("created_at").unwrap_or_default(),
        updated_at: row.try_get("updated_at").unwrap_or_default(),
    })
}

async fn migrate_latest_usage_json(pool: &SqlitePool) -> anyhow::Result<()> {
    let columns = sqlx::query("PRAGMA table_info(sessions)")
        .fetch_all(pool)
        .await?;
    let has_latest_usage_json = columns.iter().any(|row| {
        row.try_get::<String, _>("name")
            .is_ok_and(|name| name == "latest_usage_json")
    });
    if !has_latest_usage_json {
        sqlx::query("ALTER TABLE sessions ADD COLUMN latest_usage_json TEXT")
            .execute(pool)
            .await?;
    }
    Ok(())
}

async fn migrate_project_id_to_required(pool: &SqlitePool) -> anyhow::Result<()> {
    let columns = sqlx::query("PRAGMA table_info(sessions)")
        .fetch_all(pool)
        .await?;
    let project_column = columns.iter().find(|row| {
        row.try_get::<String, _>("name")
            .is_ok_and(|name| name == "project_id")
    });
    let has_project_id = project_column.is_some();
    let project_is_required = project_column.is_some_and(|row| {
        let not_null = row.try_get::<i64, _>("notnull").unwrap_or_default() == 1;
        let default_value = row
            .try_get::<Option<String>, _>("dflt_value")
            .ok()
            .flatten()
            .unwrap_or_default();
        not_null && default_value.trim_matches(['\'', '"']) == DEFAULT_PROJECT_ID
    });
    let foreign_keys = sqlx::query("PRAGMA foreign_key_list(sessions)")
        .fetch_all(pool)
        .await?;
    let project_uses_default_on_delete = foreign_keys.iter().any(|row| {
        row.try_get::<String, _>("from")
            .is_ok_and(|column| column == "project_id")
            && row
                .try_get::<String, _>("table")
                .is_ok_and(|table| table == "projects")
            && row
                .try_get::<String, _>("to")
                .is_ok_and(|column| column == "id")
            && row
                .try_get::<String, _>("on_delete")
                .is_ok_and(|action| action.eq_ignore_ascii_case("SET DEFAULT"))
    });
    if project_is_required && project_uses_default_on_delete {
        return Ok(());
    }

    let mut connection = pool.acquire().await?;
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *connection)
        .await?;
    let migration_result = async {
        let mut transaction = connection.begin().await?;
        sqlx::query("DROP TABLE IF EXISTS sessions_project_migration")
            .execute(&mut *transaction)
            .await?;
        let create_migration_table_sql = CREATE_SESSIONS_TABLE_SQL.replace(
            "CREATE TABLE IF NOT EXISTS sessions",
            "CREATE TABLE sessions_project_migration",
        );
        sqlx::query(AssertSqlSafe(create_migration_table_sql))
            .execute(&mut *transaction)
            .await?;
        let project_expression = if has_project_id {
            "COALESCE(project_id, 'default')"
        } else {
            "'default'"
        };
        let copy_sql = format!(
            r#"
            INSERT INTO sessions_project_migration
                (id, name, agent_kind, parent_id, current_model_id, project_id, workspace_path,
                 workspace_kind, session_dir, status, metadata_json, conversation_path, created_at,
                 latest_usage_json, updated_at)
            SELECT id, name, agent_kind, parent_id, current_model_id, {project_expression},
                   workspace_path, workspace_kind, session_dir, status, metadata_json,
                   conversation_path, created_at, latest_usage_json, updated_at
            FROM sessions
            "#,
        );
        sqlx::query(AssertSqlSafe(copy_sql))
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DROP TABLE sessions")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("ALTER TABLE sessions_project_migration RENAME TO sessions")
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await
    }
    .await;
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&mut *connection)
        .await?;
    migration_result?;
    let foreign_key_violations = sqlx::query("PRAGMA foreign_key_check(sessions)")
        .fetch_all(&mut *connection)
        .await?;
    anyhow::ensure!(
        foreign_key_violations.is_empty(),
        "session project migration left foreign key violations"
    );
    Ok(())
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
    async fn create_schema_adds_required_project_id_to_existing_session_tables() {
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

        let project_column = columns
            .iter()
            .find(|row| {
                row.try_get::<String, _>("name")
                    .is_ok_and(|name| name == "project_id")
            })
            .unwrap();
        assert!(columns.iter().any(|row| {
            row.try_get::<String, _>("name")
                .is_ok_and(|name| name == "latest_usage_json")
        }));
        assert_eq!(project_column.get::<i64, _>("notnull"), 1);
        assert_eq!(
            project_column
                .get::<Option<String>, _>("dflt_value")
                .unwrap()
                .trim_matches(['\'', '"']),
            DEFAULT_PROJECT_ID
        );
        let foreign_keys = sqlx::query("PRAGMA foreign_key_list(sessions)")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert!(foreign_keys.iter().any(|row| {
            row.get::<String, _>("from") == "project_id"
                && row.get::<String, _>("table") == "projects"
                && row.get::<String, _>("to") == "id"
                && row
                    .get::<String, _>("on_delete")
                    .eq_ignore_ascii_case("SET DEFAULT")
        }));

        let null_insert = sqlx::query(
            r#"
            INSERT INTO sessions (id, agent_kind, project_id, status)
            VALUES ('invalid-session', 'main', NULL, 'ready')
            "#,
        )
        .execute(&pool)
        .await;
        assert!(null_insert.is_err());
    }

    #[tokio::test]
    async fn create_schema_migrates_null_project_ids_to_default() {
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
                project_id TEXT,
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
        sqlx::query(
            r#"
            INSERT INTO sessions (id, agent_kind, project_id, status)
            VALUES ('legacy-session', 'main', NULL, 'ready')
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"
            CREATE TABLE session_mcp_server_rules (
                session_id TEXT NOT NULL,
                target_id TEXT NOT NULL,
                effect TEXT NOT NULL,
                PRIMARY KEY (session_id, target_id),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
            )
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"
            INSERT INTO session_mcp_server_rules (session_id, target_id, effect)
            VALUES ('legacy-session', 'server-1', 'include')
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        SessionData::create_schema(&pool).await.unwrap();
        let loaded = SessionData::find_by_id(&pool, "legacy-session")
            .await
            .unwrap();
        let preserved_rule_count = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM session_mcp_server_rules WHERE session_id = 'legacy-session'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        assert_eq!(loaded.project_id, DEFAULT_PROJECT_ID);
        assert_eq!(preserved_rule_count, 1);
    }

    #[tokio::test]
    async fn project_deletion_archives_bound_project_without_rebinding_sessions() {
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
            project_id: project.id.clone(),
            workspace_path: "D:/Worktrees/dolores-feature".to_string(),
            workspace_kind: WorkspaceKind::External,
            session_dir: String::new(),
            status: SessionStatus::Ready,
            extra_data: SessionExtraData::default(),
            conversation_path: String::new(),
            latest_usage_json: None,
            created_at: now,
            updated_at: now,
        };
        session.upsert(&pool).await.unwrap();

        project.delete(&pool).await.unwrap();
        let loaded = SessionData::find_by_id(&pool, "session-1").await.unwrap();

        assert_eq!(loaded.project_id, project.id);
        assert!(
            ProjectData::all(&pool)
                .await
                .unwrap()
                .iter()
                .all(|p| p.id != project.id)
        );
        assert_eq!(
            ProjectData::find_by_id(&pool, &project.id)
                .await
                .unwrap()
                .extra_data
                .get("archived"),
            Some(&serde_json::Value::Bool(true))
        );
        assert_eq!(loaded.workspace_path, "D:/Worktrees/dolores-feature");
    }

    #[tokio::test]
    async fn latest_usage_snapshot_round_trips_without_updating_session_activity() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("data.sqlite"))
            .await
            .unwrap();
        SessionData::create_schema(&pool).await.unwrap();
        let now = chrono::Utc::now();
        let session = SessionData {
            id: "session-usage".to_string(),
            name: "Usage test".to_string(),
            agent_kind: AgentKind::Main,
            parent_id: None,
            current_model_id: None,
            project_id: DEFAULT_PROJECT_ID.to_string(),
            workspace_path: String::new(),
            workspace_kind: WorkspaceKind::Managed,
            session_dir: String::new(),
            status: SessionStatus::Running,
            extra_data: SessionExtraData::default(),
            conversation_path: String::new(),
            latest_usage_json: None,
            created_at: now,
            updated_at: now,
        };
        session.upsert(&pool).await.unwrap();
        let snapshot = Usage {
            usage: rig_core::completion::Usage::new()
                .input_tokens(80)
                .output_tokens(20)
                .total_tokens(100),
            profile: crate::agent::usage::UsageProfile {
                max_context_tokens: Some(200_000),
                max_completion_tokens: Some(16_000),
            },
        };

        SessionData::update_latest_usage_json(&pool, &session.id, &snapshot)
            .await
            .unwrap();
        let loaded = SessionData::find_by_id(&pool, &session.id).await.unwrap();

        assert_eq!(loaded.latest_usage_json, Some(snapshot));
        assert_eq!(loaded.updated_at, session.updated_at);
    }
}
