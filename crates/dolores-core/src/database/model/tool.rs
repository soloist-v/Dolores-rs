use crate::database::model::Table;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Encode, Row, Sqlite, SqlitePool, Type};
use std::borrow::Borrow;
use std::fmt::Display;
use strum::{AsRefStr, EnumString};
use uuid::Uuid;

/// Wrapper over a tool spec configuration. Persistence-wise each variant lives
/// in its own table, but callers can treat this as a single `Table` value.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum ToolSpecCfg {
    Builtin(BuiltinToolCfg),
    Command(CommandToolCfg),
}

/// Persisted shape for a builtin tool spec.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BuiltinToolCfg {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Option<Value>,
    pub readonly: Option<bool>,
    #[serde(default)]
    pub config: Option<Value>,
}

impl BuiltinToolCfg {
    pub fn new_unpersisted(
        name: String,
        description: Option<String>,
        input_schema: Option<Value>,
        readonly: Option<bool>,
        config: Option<Value>,
    ) -> Self {
        Self {
            id: String::new(),
            name,
            description,
            input_schema,
            readonly,
            config,
        }
    }

    pub fn into_spec(self) -> ToolSpecCfg {
        ToolSpecCfg::Builtin(self)
    }
}

fn default_command_timeout_ms() -> u64 {
    30_000
}

/// Persisted shape for a command tool spec.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CommandToolCfg {
    pub id: String,
    pub name: String,
    pub description: String,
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
        name: String,
        description: String,
        readonly: bool,
        timeout_ms: u64,
        program: String,
        args: Vec<String>,
        cwd: Option<String>,
        input_schema: Value,
        output: OutputAdapterCfg,
    ) -> Self {
        Self {
            id: String::new(),
            name,
            description,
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
    /// NDJSON: parse stdout line by line, skipping empty lines. Each
    /// non-empty line must be a self-contained JSON value; a malformed
    /// line surfaces as a context-aware error with its 1-based line
    /// number. Output is a JSON array of the parsed values.
    JsonLines,
}

impl ToolSpecCfg {
    pub fn from_builtin(cfg: BuiltinToolCfg) -> Self {
        Self::Builtin(cfg)
    }

    pub fn from_command(cfg: CommandToolCfg) -> Self {
        Self::Command(cfg)
    }

    pub fn name(&self) -> &str {
        match self {
            ToolSpecCfg::Builtin(cfg) => &cfg.name,
            ToolSpecCfg::Command(cfg) => &cfg.name,
        }
    }
}

// -- persistence helpers -------------------------------------------------------

fn output_to_db(value: &OutputAdapterCfg) -> &'static str {
    match value {
        OutputAdapterCfg::Raw => "raw",
        OutputAdapterCfg::Json => "json",
        OutputAdapterCfg::JsonLines => "json_lines",
    }
}

fn output_from_db(value: &str) -> OutputAdapterCfg {
    value.trim().parse().unwrap_or(OutputAdapterCfg::Raw)
}

fn encode_optional_json(value: Option<&Value>) -> String {
    match value {
        Some(value) if !value.is_null() => {
            serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string())
        }
        _ => "{}".to_string(),
    }
}

fn decode_optional_json(text: Option<String>) -> Option<Value> {
    let text = text.unwrap_or_else(|| "{}".to_string());
    serde_json::from_str(&text).ok()
}

fn encode_json_vec(values: &[String]) -> String {
    serde_json::to_string(values).unwrap_or_else(|_| "[]".to_string())
}

fn decode_json_vec(text: Option<String>) -> Vec<String> {
    let text = text.unwrap_or_else(|| "[]".to_string());
    serde_json::from_str(&text).unwrap_or_default()
}

fn encode_json(value: &Value) -> String {
    if value.is_null() {
        "{}".to_string()
    } else {
        serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string())
    }
}

fn decode_json(text: Option<String>) -> Value {
    let text = text.unwrap_or_else(|| "{}".to_string());
    serde_json::from_str(&text).unwrap_or(Value::Object(Default::default()))
}

fn optional_bool_to_db(value: Option<bool>) -> Option<i64> {
    value.map(|value| if value { 1 } else { 0 })
}

fn decode_optional_bool(value: Option<i64>) -> Option<bool> {
    value.map(|value| value != 0)
}

fn ensure_id(id: &mut String) {
    if id.is_empty() {
        *id = Uuid::new_v4().to_string();
    }
}

// -- BuiltinToolCfg Table ------------------------------------------------------

impl Table for BuiltinToolCfg {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "tool_specs_builtin"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS tool_specs_builtin (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                description TEXT NOT NULL DEFAULT '',
                input_schema_json TEXT NOT NULL DEFAULT '{}',
                readonly INTEGER NOT NULL DEFAULT 0,
                config_json TEXT NOT NULL DEFAULT '{}'
            );
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        let mut id = self.id.clone();
        ensure_id(&mut id);
        let id: String = sqlx::query_scalar(
            r#"
            INSERT INTO tool_specs_builtin
                (id, name, description, input_schema_json, readonly, config_json)
            VALUES (?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                description = excluded.description,
                input_schema_json = excluded.input_schema_json,
                readonly = excluded.readonly,
                config_json = excluded.config_json
            RETURNING id
            "#,
        )
        .bind(&id)
        .bind(&self.name)
        .bind(self.description.as_deref().unwrap_or(""))
        .bind(encode_optional_json(self.input_schema.as_ref()))
        .bind(optional_bool_to_db(self.readonly))
        .bind(encode_optional_json(self.config.as_ref()))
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
            SELECT id, name, description, input_schema_json, readonly, config_json
            FROM tool_specs_builtin
            WHERE id = ?
            "#,
        )
        .bind(&id)
        .fetch_one(pool)
        .await?;
        Ok(row_to_builtin(row))
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        if self.id.is_empty() {
            anyhow::bail!("builtin tool spec id must be set to delete");
        }
        sqlx::query("DELETE FROM tool_specs_builtin WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub(crate) fn row_to_builtin(row: sqlx::sqlite::SqliteRow) -> BuiltinToolCfg {
    BuiltinToolCfg {
        id: row.try_get("id").unwrap_or_default(),
        name: row.try_get("name").unwrap_or_default(),
        description: row
            .try_get::<Option<String>, _>("description")
            .ok()
            .flatten(),
        input_schema: decode_optional_json(row.try_get("input_schema_json").ok()),
        readonly: decode_optional_bool(row.try_get::<Option<i64>, _>("readonly").ok().flatten()),
        config: decode_optional_json(row.try_get("config_json").ok()),
    }
}

// -- CommandToolCfg Table ------------------------------------------------------

impl Table for CommandToolCfg {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "tool_specs_command"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS tool_specs_command (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                description TEXT NOT NULL DEFAULT '',
                readonly INTEGER NOT NULL DEFAULT 0,
                timeout_ms INTEGER NOT NULL DEFAULT 30000,
                program TEXT NOT NULL DEFAULT '',
                args_json TEXT NOT NULL DEFAULT '[]',
                cwd TEXT,
                input_schema_json TEXT NOT NULL DEFAULT '{}',
                output TEXT NOT NULL DEFAULT 'raw'
            );
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        let mut id = self.id.clone();
        ensure_id(&mut id);
        let id: String = sqlx::query_scalar(
            r#"
            INSERT INTO tool_specs_command
                (id, name, description, readonly, timeout_ms, program, args_json,
                 cwd, input_schema_json, output)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                description = excluded.description,
                readonly = excluded.readonly,
                timeout_ms = excluded.timeout_ms,
                program = excluded.program,
                args_json = excluded.args_json,
                cwd = excluded.cwd,
                input_schema_json = excluded.input_schema_json,
                output = excluded.output
            RETURNING id
            "#,
        )
        .bind(&id)
        .bind(&self.name)
        .bind(&self.description)
        .bind(if self.readonly { 1_i64 } else { 0_i64 })
        .bind(self.timeout_ms as i64)
        .bind(&self.program)
        .bind(encode_json_vec(&self.args))
        .bind(&self.cwd)
        .bind(encode_json(&self.input_schema))
        .bind(output_to_db(&self.output))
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
            SELECT id, name, description, readonly, timeout_ms, program, args_json,
                   cwd, input_schema_json, output
            FROM tool_specs_command
            WHERE id = ?
            "#,
        )
        .bind(&id)
        .fetch_one(pool)
        .await?;
        Ok(row_to_command(row))
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        if self.id.is_empty() {
            anyhow::bail!("command tool spec id must be set to delete");
        }
        sqlx::query("DELETE FROM tool_specs_command WHERE id = ?")
            .bind(&self.id)
            .execute(pool)
            .await?;
        Ok(())
    }
}

pub(crate) fn row_to_command(row: sqlx::sqlite::SqliteRow) -> CommandToolCfg {
    CommandToolCfg {
        id: row.try_get("id").unwrap_or_default(),
        name: row.try_get("name").unwrap_or_default(),
        description: row.try_get("description").unwrap_or_default(),
        readonly: row
            .try_get::<i64, _>("readonly")
            .map(|value| value != 0)
            .unwrap_or(false),
        timeout_ms: row
            .try_get::<i64, _>("timeout_ms")
            .ok()
            .and_then(|value| u64::try_from(value).ok())
            .unwrap_or(30_000),
        program: row.try_get("program").unwrap_or_default(),
        args: decode_json_vec(row.try_get("args_json").ok()),
        cwd: row.try_get::<Option<String>, _>("cwd").ok().flatten(),
        input_schema: decode_json(row.try_get("input_schema_json").ok()),
        output: row
            .try_get::<String, _>("output")
            .map(|value| output_from_db(&value))
            .unwrap_or(OutputAdapterCfg::Raw),
    }
}

// -- ToolSpecCfg Table (enum facade) ------------------------------------------

impl Table for ToolSpecCfg {
    type PrimaryKey = String;

    fn table_name() -> &'static str {
        "tool_specs"
    }

    async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        BuiltinToolCfg::create_schema(pool).await?;
        CommandToolCfg::create_schema(pool).await?;
        Ok(())
    }

    async fn upsert(&self, pool: &SqlitePool) -> anyhow::Result<Self::PrimaryKey> {
        match self {
            ToolSpecCfg::Builtin(cfg) => cfg.upsert(pool).await,
            ToolSpecCfg::Command(cfg) => cfg.upsert(pool).await,
        }
    }

    async fn find_by_id<Q>(pool: &SqlitePool, id: &Q) -> anyhow::Result<Self>
    where
        Self::PrimaryKey: Borrow<Q>,
        Q: ?Sized + Sync + Display,
        for<'q> &'q Q: Encode<'q, Sqlite> + Type<Sqlite>,
    {
        if let Ok(cfg) = BuiltinToolCfg::find_by_id(pool, id).await {
            return Ok(ToolSpecCfg::Builtin(cfg));
        }
        if let Ok(cfg) = CommandToolCfg::find_by_id(pool, id).await {
            return Ok(ToolSpecCfg::Command(cfg));
        }
        anyhow::bail!("tool spec not found")
    }

    async fn delete(&self, pool: &SqlitePool) -> anyhow::Result<()> {
        match self {
            ToolSpecCfg::Builtin(cfg) => cfg.delete(pool).await,
            ToolSpecCfg::Command(cfg) => cfg.delete(pool).await,
        }
    }
}

// -- tests --------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_spec_roundtrip() {
        let cfg = BuiltinToolCfg::new_unpersisted(
            "read_file".into(),
            Some("Reads".into()),
            Some(serde_json::json!({"type": "object"})),
            Some(true),
            Some(serde_json::json!({"max_bytes": 1024})),
        );
        assert!(cfg.id.is_empty());
        let spec = ToolSpecCfg::from_builtin(cfg.clone());
        assert_eq!(spec.name(), "read_file");
        match spec {
            ToolSpecCfg::Builtin(roundtripped) => assert_eq!(roundtripped.name, cfg.name),
            _ => panic!("expected builtin variant"),
        }
    }

    #[test]
    fn command_spec_roundtrip() {
        let cfg = CommandToolCfg::new_unpersisted(
            "echo".into(),
            "Echo args".into(),
            false,
            5_000,
            "echo".into(),
            vec!["${arg.text}".into()],
            Some("${workspace}".into()),
            serde_json::json!({"type": "object"}),
            OutputAdapterCfg::Json,
        );
        assert!(cfg.id.is_empty());
        let spec = ToolSpecCfg::from_command(cfg.clone());
        assert_eq!(spec.name(), "echo");
        match spec {
            ToolSpecCfg::Command(roundtripped) => {
                assert_eq!(roundtripped.name, cfg.name);
                assert_eq!(roundtripped.output, OutputAdapterCfg::Json);
                assert_eq!(roundtripped.args, cfg.args);
            }
            _ => panic!("expected command variant"),
        }
    }

    #[test]
    fn output_adapter_roundtrip() {
        assert_eq!(output_to_db(&OutputAdapterCfg::Raw), "raw");
        assert_eq!(output_to_db(&OutputAdapterCfg::Json), "json");
        assert_eq!(output_to_db(&OutputAdapterCfg::JsonLines), "json_lines");
        assert_eq!(output_from_db("raw"), OutputAdapterCfg::Raw);
        assert_eq!(output_from_db("json"), OutputAdapterCfg::Json);
        assert_eq!(output_from_db("json_lines"), OutputAdapterCfg::JsonLines);
        assert_eq!(output_from_db(""), OutputAdapterCfg::Raw);
    }
}
