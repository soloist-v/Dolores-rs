use super::common::ensure_column;
use crate::database::model::{
    McpServerRecord, McpServerTransport, McpToolExposeMode, ModelRecord, ProviderRecord,
    ResolvedModelConfig, SessionMetadata, SessionStatus, SessionSummary, WorkspaceKind,
};
use crate::model::ModelCapabilities;
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{Row, SqlitePool};

pub(crate) async fn create_schema(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS sessions (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL DEFAULT '',
            workspace_path TEXT NOT NULL DEFAULT '',
            workspace_kind TEXT NOT NULL DEFAULT 'managed',
            session_dir TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT '',
            started_at TEXT NOT NULL DEFAULT '',
            ended_at TEXT,
            status TEXT NOT NULL,
            initial_user_text TEXT NOT NULL DEFAULT '',
            last_message_preview TEXT NOT NULL DEFAULT '',
            metadata_json TEXT NOT NULL DEFAULT '{}'
        );
        "#,
    )
    .execute(pool)
    .await?;
    ensure_column(
        pool,
        "sessions",
        "current_model_id",
        "TEXT NOT NULL DEFAULT ''",
    )
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_home_sessions_updated ON sessions(updated_at);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_home_sessions_status ON sessions(status);")
        .execute(pool)
        .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS providers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL DEFAULT '',
            base_url TEXT NOT NULL DEFAULT '',
            key TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT ''
        );
        "#,
    )
    .execute(pool)
    .await?;
    ensure_column(pool, "providers", "key", "TEXT NOT NULL DEFAULT ''").await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS models (
            id TEXT PRIMARY KEY,
            provider_id TEXT NOT NULL,
            name TEXT NOT NULL DEFAULT '',
            api_model TEXT NOT NULL DEFAULT '',
            modalities_json TEXT NOT NULL DEFAULT '',
            is_default INTEGER NOT NULL DEFAULT 0,
            max_retries INTEGER NOT NULL DEFAULT 0,
            max_context_tokens INTEGER NOT NULL DEFAULT 0,
            max_completion_tokens INTEGER NOT NULL DEFAULT 0,
            parallel_tool_calls INTEGER,
            created_at TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT '',
            FOREIGN KEY(provider_id) REFERENCES providers(id) ON DELETE CASCADE
        );
        "#,
    )
    .execute(pool)
    .await?;
    ensure_column(pool, "models", "is_default", "INTEGER NOT NULL DEFAULT 0").await?;
    ensure_column(
        pool,
        "models",
        "modalities_json",
        "TEXT NOT NULL DEFAULT ''",
    )
    .await?;
    create_mcp_schema(pool).await?;
    ensure_default_model(pool).await?;
    Ok(())
}

async fn create_mcp_schema(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS mcp_servers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            enabled INTEGER NOT NULL DEFAULT 1,
            transport TEXT NOT NULL DEFAULT 'stdio',
            command TEXT,
            args_json TEXT NOT NULL DEFAULT '[]',
            cwd TEXT,
            env_json TEXT NOT NULL DEFAULT '{}',
            url TEXT,
            headers_json TEXT NOT NULL DEFAULT '{}',
            auth TEXT,
            timeout_ms INTEGER,
            connect_timeout_ms INTEGER,
            tools_include_json TEXT NOT NULL DEFAULT '[]',
            tools_exclude_json TEXT NOT NULL DEFAULT '[]',
            expose TEXT NOT NULL DEFAULT 'direct',
            source TEXT NOT NULL DEFAULT 'user',
            metadata_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT ''
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_mcp_servers_name ON mcp_servers(name);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_mcp_servers_source ON mcp_servers(source);")
        .execute(pool)
        .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS mcp_server_state (
            server_id TEXT PRIMARY KEY,
            status TEXT NOT NULL DEFAULT 'unknown',
            last_error TEXT NOT NULL DEFAULT '',
            last_connected_at TEXT,
            last_seen_at TEXT,
            tools_hash TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL DEFAULT '',
            FOREIGN KEY(server_id) REFERENCES mcp_servers(id) ON DELETE CASCADE
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS mcp_tools_cache (
            server_id TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            input_schema_json TEXT NOT NULL DEFAULT '{}',
            updated_at TEXT NOT NULL DEFAULT '',
            PRIMARY KEY(server_id, tool_name),
            FOREIGN KEY(server_id) REFERENCES mcp_servers(id) ON DELETE CASCADE
        );
        "#,
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn list_sessions(pool: &SqlitePool) -> Result<Vec<SessionSummary>> {
    let rows = sqlx::query(
        r#"
        SELECT id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
               started_at, ended_at, status, initial_user_text, last_message_preview,
               current_model_id, metadata_json
        FROM sessions
        ORDER BY updated_at DESC, created_at DESC
        "#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(session_summary_from_row).collect())
}

pub(crate) async fn get_session(
    pool: &SqlitePool,
    session_id: &str,
) -> Result<Option<SessionSummary>> {
    let row = sqlx::query(
        r#"
        SELECT id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
               started_at, ended_at, status, initial_user_text, last_message_preview,
               current_model_id, metadata_json
        FROM sessions
        WHERE id = ?
        "#,
    )
    .bind(session_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(session_summary_from_row))
}

pub(crate) async fn delete_session(pool: &SqlitePool, session_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM sessions WHERE id = ?")
        .bind(session_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn rename_session(pool: &SqlitePool, session_id: &str, name: &str) -> Result<()> {
    let now: DateTime<Utc> = Utc::now();
    sqlx::query("UPDATE sessions SET name = ?, updated_at = ? WHERE id = ?")
        .bind(name)
        .bind(now.to_rfc3339())
        .bind(session_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn upsert_session_metadata(
    pool: &SqlitePool,
    metadata: SessionMetadata,
) -> Result<()> {
    let now: DateTime<Utc> = Utc::now();
    sqlx::query(
        r#"
        INSERT INTO sessions
            (id, name, workspace_path, workspace_kind, session_dir, created_at, updated_at,
             started_at, status, initial_user_text, last_message_preview, metadata_json)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, '', '', ?)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            workspace_path = excluded.workspace_path,
            workspace_kind = excluded.workspace_kind,
            session_dir = excluded.session_dir,
            updated_at = excluded.updated_at,
            status = excluded.status,
            metadata_json = excluded.metadata_json
        "#,
    )
    .bind(metadata.id)
    .bind(metadata.name)
    .bind(metadata.workspace_path)
    .bind(metadata.workspace_kind.as_str())
    .bind(metadata.session_dir)
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .bind(metadata.status.as_str())
    .bind(serde_json::to_string(&metadata.metadata)?)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn list_providers(pool: &SqlitePool) -> Result<Vec<ProviderRecord>> {
    let rows = sqlx::query("SELECT id, name, base_url, key FROM providers ORDER BY name, id")
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| ProviderRecord {
            id: row.get("id"),
            name: row.try_get("name").unwrap_or_default(),
            base_url: row.try_get("base_url").unwrap_or_default(),
            key: row.try_get("key").unwrap_or_default(),
        })
        .collect())
}

pub(crate) async fn list_models(
    pool: &SqlitePool,
    provider_id: Option<&str>,
) -> Result<Vec<ModelRecord>> {
    let (sql, provider) = if let Some(provider_id) = provider_id {
        (
            r#"
            SELECT id, provider_id, name, api_model, modalities_json,
                   is_default, max_retries, max_context_tokens, max_completion_tokens,
                   parallel_tool_calls
            FROM models
            WHERE provider_id = ?
            ORDER BY is_default DESC, name, api_model, id
            "#,
            Some(provider_id),
        )
    } else {
        (
            r#"
            SELECT id, provider_id, name, api_model, modalities_json,
                   is_default, max_retries, max_context_tokens, max_completion_tokens,
                   parallel_tool_calls
            FROM models
            ORDER BY is_default DESC, name, api_model, id
            "#,
            None,
        )
    };
    let mut query = sqlx::query(sql);
    if let Some(provider_id) = provider {
        query = query.bind(provider_id);
    }
    let rows = query.fetch_all(pool).await?;
    Ok(rows.into_iter().map(model_from_row).collect())
}

pub(crate) async fn upsert_model(pool: &SqlitePool, model: ModelRecord) -> Result<()> {
    let now: DateTime<Utc> = Utc::now();
    let model_id = model.id.clone();
    let should_set_default = model.is_default;
    sqlx::query(
        r#"
        INSERT INTO models
            (id, provider_id, name, api_model, is_default, max_retries, max_context_tokens,
             max_completion_tokens, parallel_tool_calls, modalities_json,
             created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
            provider_id = excluded.provider_id,
            name = excluded.name,
            api_model = excluded.api_model,
            modalities_json = excluded.modalities_json,
            is_default = excluded.is_default,
            max_retries = excluded.max_retries,
            max_context_tokens = excluded.max_context_tokens,
            max_completion_tokens = excluded.max_completion_tokens,
            parallel_tool_calls = excluded.parallel_tool_calls,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(model.id)
    .bind(model.provider_id)
    .bind(model.name)
    .bind(model.api_model)
    .bind(if should_set_default { 1_i64 } else { 0_i64 })
    .bind(model.max_retries as i64)
    .bind(optional_token_limit_to_db(model.max_context_tokens))
    .bind(optional_token_limit_to_db(model.max_completion_tokens))
    .bind(
        model
            .parallel_tool_calls
            .map(|value| if value { 1_i64 } else { 0_i64 }),
    )
    .bind(model_capabilities_json(&model.capabilities))
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .execute(pool)
    .await?;
    if should_set_default {
        set_default_model(pool, &model_id).await?;
    } else {
        ensure_default_model(pool).await?;
    }
    Ok(())
}

pub(crate) async fn delete_model(pool: &SqlitePool, model_id: &str) -> Result<()> {
    sqlx::query(
        r#"
        UPDATE sessions
        SET current_model_id = ''
        WHERE current_model_id = ?
        "#,
    )
    .bind(model_id)
    .execute(pool)
    .await?;
    sqlx::query("DELETE FROM models WHERE id = ?")
        .bind(model_id)
        .execute(pool)
        .await?;
    ensure_default_model(pool).await?;
    Ok(())
}

pub(crate) async fn delete_provider(pool: &SqlitePool, provider_id: &str) -> Result<()> {
    sqlx::query(
        r#"
        UPDATE sessions
        SET current_model_id = ''
        WHERE current_model_id IN (
            SELECT id FROM models WHERE provider_id = ?
        )
        "#,
    )
    .bind(provider_id)
    .execute(pool)
    .await?;
    sqlx::query("DELETE FROM models WHERE provider_id = ?")
        .bind(provider_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM providers WHERE id = ?")
        .bind(provider_id)
        .execute(pool)
        .await?;
    ensure_default_model(pool).await?;
    Ok(())
}

pub(crate) async fn list_mcp_servers(pool: &SqlitePool) -> Result<Vec<McpServerRecord>> {
    let rows = sqlx::query(
        r#"
        SELECT id, name, enabled, transport, command, args_json, cwd, env_json,
               url, headers_json, auth, timeout_ms, connect_timeout_ms,
               tools_include_json, tools_exclude_json, expose, source, metadata_json
        FROM mcp_servers
        ORDER BY name, id
        "#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(mcp_server_from_row).collect())
}

pub(crate) async fn list_mcp_servers_by_names(
    pool: &SqlitePool,
    names: &[String],
) -> Result<Vec<McpServerRecord>> {
    let mut servers = Vec::new();
    for name in names {
        let server = get_mcp_server_by_name(pool, name)
            .await?
            .ok_or_else(|| anyhow::anyhow!("MCP server not found in catalog: {}", name.trim()))?;
        servers.push(server);
    }
    Ok(servers)
}

pub(crate) async fn get_mcp_server_by_name(
    pool: &SqlitePool,
    name: &str,
) -> Result<Option<McpServerRecord>> {
    let row = sqlx::query(
        r#"
        SELECT id, name, enabled, transport, command, args_json, cwd, env_json,
               url, headers_json, auth, timeout_ms, connect_timeout_ms,
               tools_include_json, tools_exclude_json, expose, source, metadata_json
        FROM mcp_servers
        WHERE name = ?
        "#,
    )
    .bind(name.trim())
    .fetch_optional(pool)
    .await?;
    Ok(row.map(mcp_server_from_row))
}

pub(crate) async fn upsert_mcp_server(pool: &SqlitePool, server: McpServerRecord) -> Result<()> {
    let now: DateTime<Utc> = Utc::now();
    sqlx::query(
        r#"
        INSERT INTO mcp_servers
            (id, name, enabled, transport, command, args_json, cwd, env_json,
             url, headers_json, auth, timeout_ms, connect_timeout_ms,
             tools_include_json, tools_exclude_json, expose, source, metadata_json,
             created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            enabled = excluded.enabled,
            transport = excluded.transport,
            command = excluded.command,
            args_json = excluded.args_json,
            cwd = excluded.cwd,
            env_json = excluded.env_json,
            url = excluded.url,
            headers_json = excluded.headers_json,
            auth = excluded.auth,
            timeout_ms = excluded.timeout_ms,
            connect_timeout_ms = excluded.connect_timeout_ms,
            tools_include_json = excluded.tools_include_json,
            tools_exclude_json = excluded.tools_exclude_json,
            expose = excluded.expose,
            source = excluded.source,
            metadata_json = excluded.metadata_json,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(server.id)
    .bind(server.name)
    .bind(if server.enabled { 1_i64 } else { 0_i64 })
    .bind(server.transport.as_str())
    .bind(server.command)
    .bind(serde_json::to_string(&server.args)?)
    .bind(server.cwd)
    .bind(serde_json::to_string(&server.env)?)
    .bind(server.url)
    .bind(serde_json::to_string(&server.headers)?)
    .bind(server.auth)
    .bind(server.timeout_ms.map(|value| value as i64))
    .bind(server.connect_timeout_ms.map(|value| value as i64))
    .bind(serde_json::to_string(&server.tools_include)?)
    .bind(serde_json::to_string(&server.tools_exclude)?)
    .bind(server.expose.as_str())
    .bind(server.source)
    .bind(serde_json::to_string(&server.metadata)?)
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn delete_mcp_server(pool: &SqlitePool, server_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM mcp_servers WHERE id = ?")
        .bind(server_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn set_default_model(pool: &SqlitePool, model_id: &str) -> Result<()> {
    let exists = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM models WHERE id = ?")
        .bind(model_id)
        .fetch_one(pool)
        .await?
        > 0;
    if !exists {
        anyhow::bail!("model id not found: {model_id}");
    }
    clear_default_models(pool).await?;
    sqlx::query("UPDATE models SET is_default = 1 WHERE id = ?")
        .bind(model_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn upsert_provider(pool: &SqlitePool, provider: ProviderRecord) -> Result<()> {
    let now: DateTime<Utc> = Utc::now();
    sqlx::query(
        r#"
        INSERT INTO providers (id, name, base_url, key, created_at, updated_at)
        VALUES (?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
            name = excluded.name,
            base_url = excluded.base_url,
            key = excluded.key,
            updated_at = excluded.updated_at
        "#,
    )
    .bind(provider.id)
    .bind(provider.name)
    .bind(provider.base_url)
    .bind(provider.key)
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn set_session_model(
    pool: &SqlitePool,
    session_id: &str,
    model_id: &str,
) -> Result<()> {
    let now: DateTime<Utc> = Utc::now();
    sqlx::query(
        r#"
        UPDATE sessions
        SET current_model_id = ?, updated_at = ?
        WHERE id = ?
        "#,
    )
    .bind(model_id)
    .bind(now.to_rfc3339())
    .bind(session_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn session_model_id(
    pool: &SqlitePool,
    session_id: &str,
) -> Result<Option<String>> {
    let row = sqlx::query("SELECT current_model_id FROM sessions WHERE id = ?")
        .bind(session_id)
        .fetch_optional(pool)
        .await?;
    Ok(row
        .and_then(|row| row.try_get::<String, _>("current_model_id").ok())
        .filter(|id| !id.trim().is_empty()))
}

pub(crate) async fn resolve_model(
    pool: &SqlitePool,
    model_id: &str,
) -> Result<ResolvedModelConfig> {
    let row = sqlx::query(
        r#"
        SELECT m.id, p.base_url, p.key, m.api_model, m.modalities_json,
               m.max_retries, m.max_context_tokens, m.max_completion_tokens, m.parallel_tool_calls
        FROM models m
        JOIN providers p ON p.id = m.provider_id
        WHERE m.id = ?
        "#,
    )
    .bind(model_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| anyhow::anyhow!("model id not found: {model_id}"))?;
    Ok(ResolvedModelConfig {
        id: Some(row.get("id")),
        base_url: row.get("base_url"),
        key: row.get("key"),
        api_model: row.get("api_model"),
        capabilities: model_capabilities_from_row(&row),
        max_retries: row.try_get::<i64, _>("max_retries").unwrap_or(0).max(0) as usize,
        max_context_tokens: optional_token_limit_from_row(&row, "max_context_tokens"),
        max_completion_tokens: optional_token_limit_from_row(&row, "max_completion_tokens"),
        parallel_tool_calls: row
            .try_get::<Option<i64>, _>("parallel_tool_calls")
            .ok()
            .flatten()
            .map(|value| value != 0),
    })
}

pub(crate) async fn default_model_id(pool: &SqlitePool) -> Result<Option<String>> {
    ensure_default_model(pool).await?;
    let row = sqlx::query(
        r#"
        SELECT id
        FROM models
        WHERE is_default = 1
        ORDER BY name, api_model, id
        LIMIT 1
        "#,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| row.get("id")))
}

pub(crate) async fn update_session_run_started(
    pool: &SqlitePool,
    session_id: &str,
    initial_user_text: &str,
    private_dir_id: &str,
    root_generation_id: i64,
) -> Result<()> {
    let now: DateTime<Utc> = Utc::now();
    sqlx::query(
        r#"
        UPDATE sessions
        SET started_at = ?,
            ended_at = NULL,
            updated_at = ?,
            status = ?,
            initial_user_text = CASE
                WHEN TRIM(initial_user_text) = '' THEN ?
                ELSE initial_user_text
            END,
            last_message_preview = ?,
            metadata_json = json_set(COALESCE(NULLIF(metadata_json, ''), '{}'), '$.private_dir_id', ?, '$.root_generation_id', ?)
        WHERE id = ?
        "#,
    )
    .bind(now.to_rfc3339())
    .bind(now.to_rfc3339())
    .bind(SessionStatus::Running.as_str())
    .bind(initial_user_text)
    .bind(initial_user_text.chars().take(240).collect::<String>())
    .bind(private_dir_id)
    .bind(root_generation_id)
    .bind(session_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn update_session_status(
    pool: &SqlitePool,
    session_id: &str,
    status: SessionStatus,
) -> Result<()> {
    let now: DateTime<Utc> = Utc::now();
    sqlx::query("UPDATE sessions SET ended_at = ?, updated_at = ?, status = ? WHERE id = ?")
        .bind(now.to_rfc3339())
        .bind(now.to_rfc3339())
        .bind(status.as_str())
        .bind(session_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn update_session_preview(
    pool: &SqlitePool,
    session_id: &str,
    text: &str,
) -> Result<()> {
    let now: DateTime<Utc> = Utc::now();
    sqlx::query("UPDATE sessions SET last_message_preview = ?, updated_at = ? WHERE id = ?")
        .bind(text.chars().take(240).collect::<String>())
        .bind(now.to_rfc3339())
        .bind(session_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub(crate) async fn ping(pool: &SqlitePool) -> Result<()> {
    sqlx::query("SELECT 1").execute(pool).await?;
    Ok(())
}

async fn has_default_model(pool: &SqlitePool) -> Result<bool> {
    Ok(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM models WHERE is_default = 1")
            .fetch_one(pool)
            .await?
            > 0,
    )
}

async fn clear_default_models(pool: &SqlitePool) -> Result<()> {
    sqlx::query("UPDATE models SET is_default = 0")
        .execute(pool)
        .await?;
    Ok(())
}

async fn ensure_default_model(pool: &SqlitePool) -> Result<()> {
    if has_default_model(pool).await? {
        return Ok(());
    }
    sqlx::query(
        r#"
        UPDATE models
        SET is_default = 1
        WHERE id = (
            SELECT id
            FROM models
            ORDER BY name, api_model, id
            LIMIT 1
        )
        "#,
    )
    .execute(pool)
    .await?;
    Ok(())
}

fn session_summary_from_row(row: sqlx::sqlite::SqliteRow) -> SessionSummary {
    let metadata_json: Option<String> = row.try_get("metadata_json").ok();
    SessionSummary {
        id: row.get("id"),
        name: row.try_get("name").unwrap_or_default(),
        workspace_path: row.try_get("workspace_path").unwrap_or_default(),
        workspace_kind: WorkspaceKind::from_str(
            &row.try_get::<String, _>("workspace_kind")
                .unwrap_or_else(|_| "managed".to_string()),
        ),
        session_dir: row.try_get("session_dir").unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_default(),
        updated_at: row.try_get("updated_at").unwrap_or_default(),
        started_at: row.try_get("started_at").unwrap_or_default(),
        ended_at: row.try_get("ended_at").ok(),
        status: SessionStatus::from_str(&row.try_get::<String, _>("status").unwrap_or_default()),
        current_model_id: row.try_get("current_model_id").unwrap_or_default(),
        initial_user_text: row.try_get("initial_user_text").unwrap_or_default(),
        last_message_preview: row.try_get("last_message_preview").unwrap_or_default(),
        metadata: metadata_json
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .unwrap_or_else(|| serde_json::json!({})),
    }
}

fn model_from_row(row: sqlx::sqlite::SqliteRow) -> ModelRecord {
    ModelRecord {
        id: row.get("id"),
        provider_id: row.get("provider_id"),
        name: row.get("name"),
        api_model: row.get("api_model"),
        capabilities: model_capabilities_from_row(&row),
        is_default: row
            .try_get::<i64, _>("is_default")
            .map(|value| value != 0)
            .unwrap_or(false),
        max_retries: row.try_get::<i64, _>("max_retries").unwrap_or(0).max(0) as usize,
        max_context_tokens: optional_token_limit_from_row(&row, "max_context_tokens"),
        max_completion_tokens: optional_token_limit_from_row(&row, "max_completion_tokens"),
        parallel_tool_calls: row
            .try_get::<Option<i64>, _>("parallel_tool_calls")
            .ok()
            .flatten()
            .map(|value| value != 0),
    }
}

fn mcp_server_from_row(row: sqlx::sqlite::SqliteRow) -> McpServerRecord {
    let timeout_ms = row
        .try_get::<Option<i64>, _>("timeout_ms")
        .ok()
        .flatten()
        .and_then(|value| u64::try_from(value).ok());
    let connect_timeout_ms = row
        .try_get::<Option<i64>, _>("connect_timeout_ms")
        .ok()
        .flatten()
        .and_then(|value| u64::try_from(value).ok());
    McpServerRecord {
        id: row.get("id"),
        name: row.get("name"),
        enabled: row
            .try_get::<i64, _>("enabled")
            .map(|value| value != 0)
            .unwrap_or(true),
        transport: McpServerTransport::from_str(
            &row.try_get::<String, _>("transport")
                .unwrap_or_else(|_| "stdio".to_string()),
        ),
        command: optional_string(&row, "command"),
        args: json_string_vec(&row, "args_json"),
        cwd: optional_string(&row, "cwd"),
        env: json_value(&row, "env_json", serde_json::json!({})),
        url: optional_string(&row, "url"),
        headers: json_value(&row, "headers_json", serde_json::json!({})),
        auth: optional_string(&row, "auth"),
        timeout_ms,
        connect_timeout_ms,
        tools_include: json_string_vec(&row, "tools_include_json"),
        tools_exclude: json_string_vec(&row, "tools_exclude_json"),
        expose: McpToolExposeMode::from_str(
            &row.try_get::<String, _>("expose")
                .unwrap_or_else(|_| "direct".to_string()),
        ),
        source: row.try_get("source").unwrap_or_else(|_| "user".to_string()),
        metadata: json_value(&row, "metadata_json", serde_json::json!({})),
    }
}

fn optional_string(row: &sqlx::sqlite::SqliteRow, column: &str) -> Option<String> {
    row.try_get::<Option<String>, _>(column)
        .ok()
        .flatten()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn optional_token_limit_from_row(row: &sqlx::sqlite::SqliteRow, column: &str) -> Option<usize> {
    row.try_get::<i64, _>(column)
        .ok()
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| *value > 0)
}

fn optional_token_limit_to_db(value: Option<usize>) -> i64 {
    value
        .and_then(|value| i64::try_from(value).ok())
        .unwrap_or(0)
}

fn json_string_vec(row: &sqlx::sqlite::SqliteRow, column: &str) -> Vec<String> {
    row.try_get::<String, _>(column)
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
        .unwrap_or_default()
}

fn json_value(row: &sqlx::sqlite::SqliteRow, column: &str, fallback: Value) -> Value {
    row.try_get::<String, _>(column)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .unwrap_or(fallback)
}

fn model_capabilities_json(capabilities: &ModelCapabilities) -> String {
    serde_json::to_string(&capabilities.modalities).unwrap_or_else(|_| "{}".to_string())
}

fn model_capabilities_from_row(row: &sqlx::sqlite::SqliteRow) -> ModelCapabilities {
    row.try_get::<String, _>("modalities_json")
        .ok()
        .filter(|text| !text.trim().is_empty())
        .and_then(|text| serde_json::from_str::<crate::model::ModelModalities>(&text).ok())
        .map(|modalities| ModelCapabilities { modalities })
        .unwrap_or_default()
}
