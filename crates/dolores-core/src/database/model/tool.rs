use crate::database::model::{AgentKind, Table};
use crate::utils::AsPosixPath;
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::collections::BTreeSet;
use std::fmt::Display;
use std::path::{Component, Path, PathBuf};
use strum::{AsRefStr, EnumString};
use uuid::Uuid;

pub const TOOL_MANIFEST_FILE: &str = "manifest.json";
pub const CURRENT_TOOL_MANIFEST_VERSION: u32 = 1;

/// Portable tool definition stored at `<home_dir>/manifest.json`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ToolManifest {
    #[serde(default = "default_manifest_version")]
    pub manifest_version: u32,
    pub id: String,
    #[serde(default = "default_tool_version")]
    pub version: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional icon path relative to the tool home directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub spec: ToolSpecCfg,
}

impl ToolManifest {
    pub fn new(
        id: String,
        name: String,
        description: String,
        tags: Vec<String>,
        spec: ToolSpecCfg,
    ) -> Self {
        Self {
            manifest_version: CURRENT_TOOL_MANIFEST_VERSION,
            id,
            version: default_tool_version(),
            name,
            description,
            tags,
            icon: None,
            spec,
        }
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        validate_tool_id(&self.id)?;
        if self.manifest_version != CURRENT_TOOL_MANIFEST_VERSION {
            bail!(
                "unsupported tool manifest version {} for tool {} (expected {})",
                self.manifest_version,
                self.id,
                CURRENT_TOOL_MANIFEST_VERSION
            );
        }
        if self.version.trim().is_empty() {
            bail!("tool {} manifest version must not be empty", self.id);
        }
        if self.name.trim().is_empty() {
            bail!("tool {} manifest name must not be empty", self.id);
        }
        if let Some(icon) = self.icon.as_deref() {
            validate_tool_asset_path(icon)?;
        }
        Ok(())
    }

    /// Resolve the optional icon while keeping it strictly inside `home_dir`.
    pub fn resolve_icon_path(&self, home_dir: &Path) -> anyhow::Result<Option<PathBuf>> {
        let Some(icon) = self.icon.as_deref() else {
            return Ok(None);
        };
        validate_tool_asset_path(icon)?;
        Ok(Some(home_dir.join(icon)))
    }

    pub async fn load(home_dir: &Path) -> anyhow::Result<Self> {
        let path = home_dir.join(TOOL_MANIFEST_FILE);
        let metadata = tokio::fs::symlink_metadata(&path)
            .await
            .with_context(|| format!("failed to inspect tool manifest {}", path.display()))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            bail!("tool manifest is not a regular file: {}", path.display());
        }
        let bytes = tokio::fs::read(&path)
            .await
            .with_context(|| format!("failed to read tool manifest {}", path.display()))?;
        let manifest: Self = serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid tool manifest JSON: {}", path.display()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub async fn write(&self, home_dir: &Path) -> anyhow::Result<()> {
        self.validate()?;
        let path = home_dir.join(TOOL_MANIFEST_FILE);
        let temp_path = home_dir.join(format!(".{TOOL_MANIFEST_FILE}.{}", Uuid::now_v7()));
        let bytes = serde_json::to_vec_pretty(self)?;
        if let Err(error) = tokio::fs::write(&temp_path, bytes).await {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(error).with_context(|| {
                format!(
                    "failed to write temporary tool manifest {}",
                    temp_path.display()
                )
            });
        }

        #[cfg(windows)]
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            tokio::fs::remove_file(&path)
                .await
                .with_context(|| format!("failed to replace tool manifest {}", path.display()))?;
        }
        if let Err(error) = tokio::fs::rename(&temp_path, &path).await {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(error)
                .with_context(|| format!("failed to install tool manifest {}", path.display()));
        }
        Ok(())
    }
}

fn validate_tool_asset_path(path: &str) -> anyhow::Result<()> {
    let path = Path::new(path);
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        })
    {
        bail!("tool icon path must be a relative path inside the tool home")
    }
    Ok(())
}

/// Local registration and authorization policy for one installed tool.
/// Portable tool metadata and behavior are deliberately not persisted here.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ToolRegistration {
    pub id: String,
    pub home_dir: String,
    pub allowed_agent_kinds: BTreeSet<AgentKind>,
}

impl ToolRegistration {
    pub fn new_unpersisted(id: String) -> Self {
        Self {
            home_dir: format!("${{tools_dir}}/{id}"),
            id,
            allowed_agent_kinds: BTreeSet::from([AgentKind::Main, AgentKind::Sub]),
        }
    }

    pub fn resolve_home_dir(&self, data_home: &Path, tools_dir: &Path) -> anyhow::Result<PathBuf> {
        let template = if self.home_dir.trim().is_empty() {
            format!("${{tools_dir}}/{}", self.id)
        } else {
            self.home_dir.clone()
        };
        let rendered = template
            .replace("${tools_dir}", &tools_dir.as_posix_path())
            .replace("${data_home}", &data_home.as_posix_path());
        if rendered.contains("${") {
            bail!(
                "tool {} home directory contains an unsupported placeholder: {}",
                self.id,
                rendered
            );
        }
        let path = PathBuf::from(rendered);
        let path = if path.is_absolute() {
            path
        } else {
            data_home.join(path)
        };
        let lexical_root = normalize_lexically(tools_dir);
        let lexical_home = normalize_lexically(&path);
        if lexical_home == lexical_root || !lexical_home.starts_with(&lexical_root) {
            bail!(
                "tool {} home directory is outside tools root: {}",
                self.id,
                path.display()
            );
        }
        Ok(lexical_home)
    }

    pub async fn all(pool: &SqlitePool) -> anyhow::Result<Vec<Self>> {
        let rows =
            sqlx::query("SELECT id, home_dir, allowed_agent_kinds_json FROM tools ORDER BY id")
                .fetch_all(pool)
                .await?;
        rows.into_iter().map(row_to_registration).collect()
    }

    pub async fn query(
        pool: &SqlitePool,
        limit: usize,
        offset: usize,
    ) -> anyhow::Result<Vec<Self>> {
        let rows = sqlx::query(
            "SELECT id, home_dir, allowed_agent_kinds_json FROM tools ORDER BY id LIMIT ? OFFSET ?",
        )
        .bind(limit as i64)
        .bind(offset as i64)
        .fetch_all(pool)
        .await?;
        rows.into_iter().map(row_to_registration).collect()
    }

    pub async fn insert(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        validate_tool_id(&self.id)?;
        sqlx::query("INSERT INTO tools (id, home_dir, allowed_agent_kinds_json) VALUES (?, ?, ?)")
            .bind(&self.id)
            .bind(self.persisted_home_dir())
            .bind(serde_json::to_string(&self.allowed_agent_kinds)?)
            .execute(pool)
            .await?;
        Ok(())
    }

    fn persisted_home_dir(&self) -> String {
        if self.home_dir.trim().is_empty() {
            format!("${{tools_dir}}/{}", self.id)
        } else {
            self.home_dir.clone()
        }
    }
}

/// A manifest joined with its local registration for runtime and service APIs.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct InstalledTool {
    pub manifest: ToolManifest,
    pub registration: ToolRegistration,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "type", content = "config", rename_all = "snake_case")]
pub enum ToolSpecCfg {
    Command(CommandToolCfg),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct CommandToolCfg {
    #[serde(default)]
    pub readonly: bool,
    #[serde(default = "default_command_timeout_ms")]
    pub timeout_ms: u64,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: Option<String>,
    #[serde(default)]
    pub input_schema: Value,
    #[serde(default)]
    pub output: OutputAdapterCfg,
}

impl CommandToolCfg {
    pub fn new_unpersisted(
        readonly: bool,
        timeout_ms: u64,
        program: String,
        args: Vec<String>,
        cwd: Option<String>,
        input_schema: Value,
        output: OutputAdapterCfg,
    ) -> Self {
        Self {
            readonly,
            timeout_ms,
            program,
            args,
            cwd,
            input_schema,
            output,
        }
    }

    pub fn into_spec(self) -> ToolSpecCfg {
        ToolSpecCfg::Command(self)
    }
}

#[derive(
    Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, AsRefStr, EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum OutputAdapterCfg {
    #[default]
    Raw,
    Json,
    JsonLines,
}

impl ToolSpecCfg {
    pub fn from_command(cfg: CommandToolCfg) -> Self {
        Self::Command(cfg)
    }
}

impl Table for ToolRegistration {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "tools"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS tools (
                id TEXT PRIMARY KEY,
                home_dir TEXT NOT NULL DEFAULT '',
                allowed_agent_kinds_json TEXT NOT NULL DEFAULT '["main","sub"]'
            );
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        validate_tool_id(&self.id)?;
        sqlx::query(
            r#"
            INSERT INTO tools (id, home_dir, allowed_agent_kinds_json)
            VALUES (?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                home_dir = excluded.home_dir,
                allowed_agent_kinds_json = excluded.allowed_agent_kinds_json
            RETURNING id
            "#,
        )
        .bind(&self.id)
        .bind(self.persisted_home_dir())
        .bind(serde_json::to_string(&self.allowed_agent_kinds)?)
        .fetch_one(pool)
        .await?
        .try_get("id")
        .map_err(Into::into)
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        let row =
            sqlx::query("SELECT id, home_dir, allowed_agent_kinds_json FROM tools WHERE id = ?")
                .bind(id)
                .fetch_one(pool)
                .await?;
        row_to_registration(row)
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        validate_tool_id(&self.id)?;
        sqlx::query("DELETE FROM tools WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

fn row_to_registration(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<ToolRegistration> {
    let id: String = row.try_get("id")?;
    let allowed_json: String = row.try_get("allowed_agent_kinds_json")?;
    Ok(ToolRegistration {
        home_dir: row.try_get("home_dir")?,
        allowed_agent_kinds: serde_json::from_str(&allowed_json)
            .with_context(|| format!("invalid tool agent authorization JSON for {id}"))?,
        id,
    })
}

fn validate_tool_id(id: &str) -> anyhow::Result<()> {
    let mut components = Path::new(id).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(component)), None) if component == std::ffi::OsStr::new(id) => {
            Ok(())
        }
        _ => bail!("tool id must be a non-empty path-safe name: {id:?}"),
    }
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(Component::ParentDir.as_os_str());
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn default_manifest_version() -> u32 {
    CURRENT_TOOL_MANIFEST_VERSION
}

fn default_tool_version() -> String {
    "0.1.0".to_string()
}

fn default_command_timeout_ms() -> u64 {
    30_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_manifest(id: &str) -> ToolManifest {
        ToolManifest::new(
            id.to_string(),
            "sample".into(),
            "sample tool".into(),
            vec!["local".into(), "command".into()],
            CommandToolCfg::new_unpersisted(
                true,
                1_000,
                "sample-program".into(),
                vec!["--flag".into()],
                None,
                json!({"type": "object"}),
                OutputAdapterCfg::Json,
            )
            .into_spec(),
        )
    }

    #[tokio::test]
    async fn registration_round_trip_does_not_store_manifest_spec() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        ToolRegistration::create_schema(&pool).await.unwrap();
        let mut registration = ToolRegistration::new_unpersisted("sample".into());
        registration.allowed_agent_kinds = BTreeSet::from([AgentKind::Recovery]);
        registration.upsert(&pool).await.unwrap();
        let loaded = ToolRegistration::find_by_id(&pool, "sample").await.unwrap();
        assert_eq!(loaded, registration);

        let columns = sqlx::query("PRAGMA table_info(tools)")
            .fetch_all(&pool)
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.try_get::<String, _>("name").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(columns, vec!["id", "home_dir", "allowed_agent_kinds_json"]);
    }

    #[tokio::test]
    async fn manifest_round_trip_uses_json_file() {
        let temp = tempfile::tempdir().unwrap();
        let manifest = sample_manifest("sample");
        manifest.write(temp.path()).await.unwrap();
        let loaded = ToolManifest::load(temp.path()).await.unwrap();
        assert_eq!(loaded, manifest);
        assert!(temp.path().join(TOOL_MANIFEST_FILE).is_file());
    }

    #[test]
    fn manifest_icon_must_stay_inside_tool_home() {
        let mut manifest = sample_manifest("sample");
        manifest.icon = Some("assets/icon.png".into());
        assert!(manifest.validate().is_ok());
        assert_eq!(
            manifest.resolve_icon_path(Path::new("tool-home")).unwrap(),
            Some(PathBuf::from("tool-home/assets/icon.png"))
        );

        manifest.icon = Some("../icon.png".into());
        assert!(manifest.validate().is_err());
    }
}
