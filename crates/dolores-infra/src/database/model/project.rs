use crate::database::model::Table;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{Encode, Row, Sqlite, SqliteConnection, SqlitePool, Type};
use std::borrow::Borrow;
use std::fmt::Display;

pub const DEFAULT_PROJECT_ID: &str = "default";
pub const DEFAULT_PROJECT_NAME: &str = "Default";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProjectData {
    pub id: String,
    pub name: String,
    /// Default workspace for new sessions. Sessions may use any workspace path.
    pub root_path: Option<String>,
    #[serde(default)]
    pub extra_data: Map<String, Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl ProjectData {
    pub fn default_project() -> Self {
        let now = chrono::Utc::now();
        let mut extra_data = Map::new();
        extra_data.insert("system".to_string(), Value::Bool(true));
        Self {
            id: DEFAULT_PROJECT_ID.to_string(),
            name: DEFAULT_PROJECT_NAME.to_string(),
            root_path: None,
            extra_data,
            created_at: now,
            updated_at: now,
        }
    }

    pub async fn all(pool: &SqlitePool) -> anyhow::Result<Vec<Self>> {
        let rows = sqlx::query(
            r#"
            SELECT id, name, root_path, metadata_json, created_at, updated_at
            FROM projects
            WHERE COALESCE(json_extract(metadata_json,'$.archived'),0)<>1
            ORDER BY CASE WHEN id = ? THEN 0 ELSE 1 END, name COLLATE NOCASE, id
            "#,
        )
        .bind(DEFAULT_PROJECT_ID)
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_project).collect()
    }

    pub(crate) async fn upsert_in(&self, connection: &mut SqliteConnection) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            INSERT INTO projects
                (id, name, root_path, metadata_json, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                root_path = excluded.root_path,
                metadata_json = excluded.metadata_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&self.id)
        .bind(&self.name)
        .bind(&self.root_path)
        .bind(serde_json::to_string(&self.extra_data)?)
        .bind(&self.created_at)
        .bind(&self.updated_at)
        .execute(connection)
        .await?;
        Ok(())
    }
}

impl Table for ProjectData {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "projects"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                root_path TEXT,
                metadata_json TEXT NOT NULL DEFAULT '{}',
                created_at TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL DEFAULT ''
            )
            "#,
        )
        .execute(pool)
        .await?;
        let default_project = ProjectData::default_project();
        sqlx::query(
            r#"
            INSERT INTO projects
                (id, name, root_path, metadata_json, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO NOTHING
            "#,
        )
        .bind(&default_project.id)
        .bind(&default_project.name)
        .bind(&default_project.root_path)
        .bind(serde_json::to_string(&default_project.extra_data)?)
        .bind(&default_project.created_at)
        .bind(&default_project.updated_at)
        .execute(pool)
        .await?;
        sqlx::query(
            r#"
            CREATE INDEX IF NOT EXISTS idx_projects_name
            ON projects(name COLLATE NOCASE, id)
            "#,
        )
        .execute(pool)
        .await?;
        sqlx::query(
            r#"
            CREATE INDEX IF NOT EXISTS idx_projects_root_path
            ON projects(root_path)
            WHERE root_path IS NOT NULL
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        sqlx::query(
            r#"
            INSERT INTO projects
                (id, name, root_path, metadata_json, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                root_path = excluded.root_path,
                metadata_json = excluded.metadata_json,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&self.id)
        .bind(&self.name)
        .bind(&self.root_path)
        .bind(serde_json::to_string(&self.extra_data)?)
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
            SELECT id, name, root_path, metadata_json, created_at, updated_at
            FROM projects
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        row_to_project(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.id != DEFAULT_PROJECT_ID,
            "the default project cannot be deleted"
        );
        let bound: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE project_id=?")
            .bind(&self.id)
            .fetch_one(pool)
            .await?;
        if bound > 0 {
            sqlx::query("UPDATE projects SET metadata_json=json_set(metadata_json,'$.archived',json('true')) WHERE id=?").bind(&self.id).execute(pool).await?;
            return Ok(());
        }
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub fn row_to_project(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<ProjectData> {
    let metadata_json = row
        .try_get::<String, _>("metadata_json")
        .unwrap_or_else(|_| "{}".to_string());
    Ok(ProjectData {
        id: row.get("id"),
        name: row.try_get("name").unwrap_or_default(),
        root_path: row.try_get("root_path").unwrap_or_default(),
        extra_data: serde_json::from_str(&metadata_json).unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_default(),
        updated_at: row.try_get("updated_at").unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use serde_json::json;

    #[tokio::test]
    async fn project_round_trips_without_constraining_its_root_path() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("data.sqlite"))
            .await
            .unwrap();
        ProjectData::create_schema(&pool).await.unwrap();
        let now = chrono::Utc::now();
        let mut extra_data = Map::new();
        extra_data.insert("pinned".to_string(), json!(true));
        let project = ProjectData {
            id: "project-1".to_string(),
            name: "Dolores".to_string(),
            root_path: Some("D:/Workspace/Dolores".to_string()),
            extra_data,
            created_at: now,
            updated_at: now,
        };

        project.upsert(&pool).await.unwrap();
        let loaded = ProjectData::find_by_id(&pool, "project-1").await.unwrap();

        assert_eq!(loaded.name, "Dolores");
        assert_eq!(loaded.root_path.as_deref(), Some("D:/Workspace/Dolores"));
        assert_eq!(loaded.extra_data.get("pinned"), Some(&json!(true)));
    }

    #[tokio::test]
    async fn schema_seeds_the_default_project_first() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("data.sqlite"))
            .await
            .unwrap();
        ProjectData::create_schema(&pool).await.unwrap();

        let projects = ProjectData::all(&pool).await.unwrap();

        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].id, DEFAULT_PROJECT_ID);
        assert_eq!(projects[0].root_path, None);
    }
}
