use crate::settings::{
    McpServerDraft, McpServerRow, ModelDraft, ModelRow, ProviderDraft, ProviderRow,
};
use dolores_core::config::AppConfig;
use dolores_core::model::ModelCapabilities;
use dolores_core::storage::{
    DataHome, DeleteSessionResult, McpServerRecord, McpServerTransport, McpToolExposeMode,
    ModelRecord, ProviderRecord, default_data_home,
};
use dolores_core::utils::paths::current_exe_dir;
use serde::{Deserialize, Serialize};
use std::env;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct DesktopSettings {
    pub data_home: Option<String>,
    pub log_dir: Option<String>,
    pub vscode_path: Option<String>,
    pub global_stop_hotkey: Option<String>,
    pub window: Option<DesktopWindowSettings>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct DesktopWindowSettings {
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub maximized: bool,
}

pub const DEFAULT_GLOBAL_STOP_HOTKEY: &str = "Ctrl+Alt+Esc";
pub const DEFAULT_WINDOW_WIDTH: u32 = 1320;
pub const DEFAULT_WINDOW_HEIGHT: u32 = 860;
pub const MIN_WINDOW_WIDTH: u32 = 900;
pub const MIN_WINDOW_HEIGHT: u32 = 620;

pub fn desktop_stop_hotkey(settings: &DesktopSettings) -> String {
    settings
        .global_stop_hotkey
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_GLOBAL_STOP_HOTKEY)
        .to_string()
}

pub fn configured_stop_hotkey_sync() -> String {
    load_desktop_settings_sync()
        .as_ref()
        .map(desktop_stop_hotkey)
        .unwrap_or_else(|_| DEFAULT_GLOBAL_STOP_HOTKEY.to_string())
}

pub fn desktop_window_size(settings: &DesktopSettings) -> DesktopWindowSettings {
    settings
        .window
        .map(normalize_window_size)
        .unwrap_or(DesktopWindowSettings {
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
            x: None,
            y: None,
            maximized: false,
        })
}

pub fn configured_window_size_sync() -> DesktopWindowSettings {
    load_desktop_settings_sync()
        .as_ref()
        .map(desktop_window_size)
        .unwrap_or_else(|_| DesktopWindowSettings {
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
            x: None,
            y: None,
            maximized: false,
        })
}

pub fn save_desktop_window_state_sync(window: DesktopWindowSettings) -> anyhow::Result<()> {
    let mut settings = load_desktop_settings_sync().unwrap_or_default();
    settings.window = Some(normalize_window_size(window));
    save_desktop_settings_sync(&settings)
}

pub async fn configured_data_home() -> anyhow::Result<PathBuf> {
    let settings = load_desktop_settings().await?;
    data_home_from_settings(&settings)
}

pub fn default_log_dir() -> anyhow::Result<PathBuf> {
    let settings = load_desktop_settings_sync().unwrap_or_default();
    Ok(data_home_from_settings(&settings)?.join("logs"))
}

pub fn configured_log_dir_sync() -> anyhow::Result<PathBuf> {
    let settings = load_desktop_settings_sync()?;
    if let Some(log_dir) = settings
        .log_dir
        .as_deref()
        .filter(|path| !path.trim().is_empty())
    {
        desktop_config_path_to_absolute(log_dir)
    } else {
        Ok(data_home_from_settings(&settings)?.join("logs"))
    }
}

fn data_home_from_settings(settings: &DesktopSettings) -> anyhow::Result<PathBuf> {
    if let Some(data_home) = settings
        .data_home
        .as_deref()
        .filter(|path| !path.trim().is_empty())
    {
        desktop_config_path_to_absolute(data_home)
    } else {
        default_data_home()
    }
}

pub async fn load_desktop_settings() -> anyhow::Result<DesktopSettings> {
    let path = desktop_settings_path()?;
    if tokio::fs::try_exists(&path).await? {
        let text = tokio::fs::read_to_string(path).await?;
        return Ok(serde_json::from_str(&text)?);
    }
    let legacy_path = legacy_desktop_settings_path()?;
    if tokio::fs::try_exists(&legacy_path).await? {
        let text = tokio::fs::read_to_string(&legacy_path).await?;
        let settings = serde_json::from_str::<DesktopSettings>(&text)?;
        let _ = save_desktop_settings(&settings).await;
        return Ok(settings);
    }
    Ok(DesktopSettings::default())
}

fn load_desktop_settings_sync() -> anyhow::Result<DesktopSettings> {
    let path = desktop_settings_path()?;
    if path.exists() {
        let text = std::fs::read_to_string(path)?;
        return Ok(serde_json::from_str(&text)?);
    }
    let legacy_path = legacy_desktop_settings_path()?;
    if legacy_path.exists() {
        let text = std::fs::read_to_string(legacy_path)?;
        return Ok(serde_json::from_str(&text)?);
    }
    Ok(DesktopSettings::default())
}

pub async fn save_desktop_settings(settings: &DesktopSettings) -> anyhow::Result<()> {
    let path = desktop_settings_path()?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let settings = normalized_desktop_settings_for_save(settings)?;
    let text = serde_json::to_string_pretty(&settings)?;
    tokio::fs::write(path, text).await?;
    Ok(())
}

fn save_desktop_settings_sync(settings: &DesktopSettings) -> anyhow::Result<()> {
    let path = desktop_settings_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let settings = normalized_desktop_settings_for_save(settings)?;
    let text = serde_json::to_string_pretty(&settings)?;
    std::fs::write(path, text)?;
    Ok(())
}

pub fn desktop_config_path_to_absolute(value: &str) -> anyhow::Result<PathBuf> {
    let path = PathBuf::from(value.trim());
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(current_exe_dir()?.join(path))
    }
}

pub fn desktop_path_to_config_string(path: &Path) -> String {
    desktop_path_to_config_string_inner(path).unwrap_or_else(|_| path_string(path))
}

fn normalized_desktop_settings_for_save(
    settings: &DesktopSettings,
) -> anyhow::Result<DesktopSettings> {
    let mut next = settings.clone();
    next.data_home = normalize_optional_desktop_path(next.data_home.as_deref())?;
    next.log_dir = normalize_optional_desktop_path(next.log_dir.as_deref())?;
    next.vscode_path = normalize_optional_desktop_path(next.vscode_path.as_deref())?;
    Ok(next)
}

fn normalize_optional_desktop_path(value: Option<&str>) -> anyhow::Result<Option<String>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    Ok(Some(desktop_path_to_config_string_inner(
        &desktop_config_path_to_absolute(value)?,
    )?))
}

fn desktop_path_to_config_string_inner(path: &Path) -> anyhow::Result<String> {
    let exe_dir = current_exe_dir()?;
    let path = absolutize_desktop_path(path)?;
    if let Ok(relative) = path.strip_prefix(&exe_dir)
        && !relative.as_os_str().is_empty()
    {
        return Ok(path_string(relative));
    }
    Ok(path_string(&path))
}

fn absolutize_desktop_path(path: &Path) -> anyhow::Result<PathBuf> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(current_exe_dir()?.join(path))
    }
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn normalize_window_size(size: DesktopWindowSettings) -> DesktopWindowSettings {
    DesktopWindowSettings {
        width: size.width.clamp(MIN_WINDOW_WIDTH, 4096),
        height: size.height.clamp(MIN_WINDOW_HEIGHT, 2160),
        x: size.x,
        y: size.y,
        maximized: size.maximized,
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

pub async fn load_data_home_config_yaml(data_home: &Path) -> anyhow::Result<String> {
    tokio::fs::create_dir_all(data_home).await?;
    let data_home_config = data_home.join("config.yaml");
    if tokio::fs::try_exists(&data_home_config).await? {
        let text = tokio::fs::read_to_string(&data_home_config).await?;
        let sanitized = sanitize_config_yaml(&text);
        if sanitized != text {
            tokio::fs::write(&data_home_config, &sanitized).await?;
        }
        return Ok(sanitized);
    }
    let text = load_default_config_yaml().await?;
    tokio::fs::write(&data_home_config, &text).await?;
    Ok(text)
}

pub async fn save_data_home_config_yaml(data_home: &Path, content: &str) -> anyhow::Result<()> {
    tokio::fs::create_dir_all(data_home).await?;
    tokio::fs::write(data_home.join("config.yaml"), sanitize_config_yaml(content)).await?;
    Ok(())
}

pub async fn list_model_rows(store: &DataHome) -> anyhow::Result<Vec<ModelRow>> {
    let providers = store.list_providers().await?;
    let models = store.list_models(None).await?;
    Ok(models
        .into_iter()
        .map(|model| {
            let provider_id = model.provider_id.clone();
            let provider = providers.iter().find(|provider| provider.id == provider_id);
            let base_url = provider
                .map(|provider| provider.base_url.clone())
                .unwrap_or_default();
            let provider_name = provider
                .map(|provider| provider.name.clone())
                .unwrap_or_default();
            let key = provider
                .map(|provider| provider.key.clone())
                .unwrap_or_default();
            ModelRow {
                id: model.id,
                provider_id,
                provider_name,
                name: model.name,
                api_model: model.api_model,
                modalities: model.capabilities.modalities,
                base_url,
                key,
                is_default: model.is_default,
                max_retries: model.max_retries,
                max_context_tokens: model.max_context_tokens,
                max_completion_tokens: model.max_completion_tokens,
                parallel_tool_calls: model.parallel_tool_calls,
            }
        })
        .collect())
}

pub async fn list_provider_rows(store: &DataHome) -> anyhow::Result<Vec<ProviderRow>> {
    Ok(store
        .list_providers()
        .await?
        .into_iter()
        .map(|provider| ProviderRow {
            id: provider.id,
            name: provider.name,
            base_url: provider.base_url,
            key: provider.key,
        })
        .collect())
}

pub async fn list_mcp_server_rows(store: &DataHome) -> anyhow::Result<Vec<McpServerRow>> {
    store
        .list_mcp_servers()
        .await?
        .into_iter()
        .map(mcp_server_row)
        .collect()
}

pub async fn add_provider_to_database(
    store: DataHome,
    draft: ProviderDraft,
) -> anyhow::Result<String> {
    let name = draft.name.trim();
    let base_url = draft.base_url.trim();
    let key = draft.key.trim();
    if base_url.is_empty() {
        anyhow::bail!("Provider base URL is required");
    }
    if key.is_empty() {
        anyhow::bail!("Provider API key is required");
    }
    let provider_id = draft
        .id
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    store
        .upsert_provider(ProviderRecord {
            id: provider_id.clone(),
            name: if name.is_empty() {
                base_url.to_string()
            } else {
                name.to_string()
            },
            base_url: base_url.to_string(),
            key: key.to_string(),
        })
        .await?;
    for mut model in draft.models {
        model.provider_id = Some(provider_id.clone());
        add_model_to_database(store.clone(), model).await?;
    }
    Ok(provider_id)
}

pub async fn add_model_to_database(store: DataHome, draft: ModelDraft) -> anyhow::Result<String> {
    let name = draft.name.trim();
    let api_model = draft.api_model.trim();
    if api_model.is_empty() {
        anyhow::bail!("API model id is required");
    }
    let max_retries = parse_usize_field(&draft.max_retries, "Max retries")?;
    let max_context_tokens = parse_usize_field(&draft.max_context_tokens, "Max context tokens")?;
    let max_completion_tokens =
        parse_usize_field(&draft.max_completion_tokens, "Max completion tokens")?;
    if max_completion_tokens >= max_context_tokens {
        anyhow::bail!("Max completion tokens must be smaller than max context tokens");
    }
    let provider_id = draft
        .provider_id
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("Select a provider before adding a model"))?;
    let model_id = draft
        .id
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    store
        .upsert_model(ModelRecord {
            id: model_id.clone(),
            provider_id,
            name: if name.is_empty() {
                api_model.to_string()
            } else {
                name.to_string()
            },
            api_model: api_model.to_string(),
            capabilities: ModelCapabilities {
                modalities: draft.modalities,
            },
            is_default: draft.is_default,
            max_retries,
            max_context_tokens,
            max_completion_tokens,
            parallel_tool_calls: Some(draft.parallel_tool_calls),
        })
        .await?;
    Ok(model_id)
}

pub async fn save_mcp_server_to_database(
    store: DataHome,
    draft: McpServerDraft,
) -> anyhow::Result<String> {
    let name = draft.name.trim();
    if name.is_empty() {
        anyhow::bail!("MCP server name is required");
    }
    let transport = McpServerTransport::from_str(&draft.transport);
    let command = optional_trimmed_string(&draft.command);
    let url = optional_trimmed_string(&draft.url);
    match transport {
        McpServerTransport::Stdio => {
            if command.is_none() {
                anyhow::bail!("MCP stdio server command is required");
            }
        }
        McpServerTransport::StreamableHttp | McpServerTransport::Sse => {
            if url.is_none() {
                anyhow::bail!("MCP HTTP/SSE server URL is required");
            }
        }
        McpServerTransport::Unknown => {
            anyhow::bail!("Unsupported MCP transport: {}", draft.transport);
        }
    }
    let server_id = draft
        .id
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    store
        .upsert_mcp_server(McpServerRecord {
            id: server_id.clone(),
            name: name.to_string(),
            enabled: draft.enabled,
            transport,
            command,
            args: parse_text_list(&draft.args),
            cwd: optional_trimmed_string(&draft.cwd),
            env: parse_json_object_or_empty(&draft.env_json, "Environment JSON")?,
            url,
            headers: parse_json_object_or_empty(&draft.headers_json, "Headers JSON")?,
            auth: optional_trimmed_string(&draft.auth),
            timeout_ms: parse_optional_u64(&draft.timeout_ms, "Call timeout ms")?,
            connect_timeout_ms: parse_optional_u64(
                &draft.connect_timeout_ms,
                "Connect timeout ms",
            )?,
            tools_include: parse_text_list(&draft.tools_include),
            tools_exclude: parse_text_list(&draft.tools_exclude),
            expose: McpToolExposeMode::Direct,
            source: "user".to_string(),
            metadata: serde_json::json!({}),
        })
        .await?;
    Ok(server_id)
}

pub async fn delete_mcp_server_from_database(
    store: DataHome,
    server_id: &str,
) -> anyhow::Result<()> {
    if server_id.trim().is_empty() {
        anyhow::bail!("Select an MCP server first");
    }
    store.delete_mcp_server(server_id).await
}

pub async fn delete_model_from_database(store: DataHome, model_id: &str) -> anyhow::Result<()> {
    if model_id.trim().is_empty() {
        anyhow::bail!("Select a model first");
    }
    store.delete_model(model_id).await
}

pub async fn delete_provider_from_database(
    store: DataHome,
    provider_id: &str,
) -> anyhow::Result<()> {
    if provider_id.trim().is_empty() {
        anyhow::bail!("Select a provider first");
    }
    store.delete_provider(provider_id).await
}

pub async fn delete_session_from_database(
    store: DataHome,
    session_id: &str,
    delete_workspace: bool,
) -> anyhow::Result<DeleteSessionResult> {
    if session_id.trim().is_empty() {
        anyhow::bail!("Select a session first");
    }
    store
        .delete_session_with_options(session_id, delete_workspace)
        .await
}

async fn load_default_config_yaml() -> anyhow::Result<String> {
    for path in default_config_yaml_candidate_paths()? {
        if tokio::fs::try_exists(&path).await? {
            return Ok(tokio::fs::read_to_string(path).await?);
        }
    }
    Ok(default_config_yaml())
}

fn default_config_yaml_candidate_paths() -> anyhow::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    if let Ok(exe) = env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        paths.push(exe_dir.join("config.yaml"));
        paths.push(exe_dir.join("bin").join("config.yaml"));
    }
    let cwd = env::current_dir()?;
    paths.push(cwd.join("config.yaml"));
    paths.push(cwd.join("bin").join("config.yaml"));
    Ok(paths)
}

fn default_config_yaml() -> String {
    serde_yaml::to_string(&AppConfig::default()).unwrap_or_default()
}

fn mcp_server_row(server: McpServerRecord) -> anyhow::Result<McpServerRow> {
    Ok(McpServerRow {
        id: server.id,
        name: server.name,
        enabled: server.enabled,
        transport: server.transport.as_str().to_string(),
        command: server.command.unwrap_or_default(),
        args: server.args.join("\n"),
        cwd: server.cwd.unwrap_or_default(),
        env_json: pretty_json(server.env)?,
        url: server.url.unwrap_or_default(),
        headers_json: pretty_json(server.headers)?,
        auth: server.auth.unwrap_or_default(),
        timeout_ms: server
            .timeout_ms
            .map(|value| value.to_string())
            .unwrap_or_default(),
        connect_timeout_ms: server
            .connect_timeout_ms
            .map(|value| value.to_string())
            .unwrap_or_default(),
        tools_include: server.tools_include.join("\n"),
        tools_exclude: server.tools_exclude.join("\n"),
    })
}

fn pretty_json(value: serde_json::Value) -> anyhow::Result<String> {
    Ok(serde_json::to_string_pretty(&value)?)
}

fn optional_trimmed_string(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn parse_text_list(value: &str) -> Vec<String> {
    value
        .lines()
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_json_object_or_empty(value: &str, label: &str) -> anyhow::Result<serde_json::Value> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(serde_json::json!({}));
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value)
        .map_err(|exc| anyhow::anyhow!("{label} is invalid JSON: {exc}"))?;
    if !parsed.is_object() {
        anyhow::bail!("{label} must be a JSON object");
    }
    Ok(parsed)
}

fn parse_optional_u64(value: &str, label: &str) -> anyhow::Result<Option<u64>> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse::<u64>()
        .map(Some)
        .map_err(|_| anyhow::anyhow!("{label} must be a positive integer"))
}

fn sanitize_config_yaml(content: &str) -> String {
    let Ok(mut value) = serde_yaml::from_str::<serde_yaml::Value>(content) else {
        return content.to_string();
    };
    if let Some(agent) = value
        .as_mapping_mut()
        .and_then(|root| root.get_mut(&serde_yaml::Value::String("agent".to_string())))
        .and_then(serde_yaml::Value::as_mapping_mut)
    {
        agent.remove(&serde_yaml::Value::String("system_prompt".to_string()));
        agent.remove(&serde_yaml::Value::String("identity".to_string()));
    }
    let mut text = serde_yaml::to_string(&value).unwrap_or_else(|_| content.to_string());
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

fn desktop_settings_path() -> anyhow::Result<PathBuf> {
    Ok(current_exe_dir()?.join("desktop-settings.json"))
}

fn legacy_desktop_settings_path() -> anyhow::Result<PathBuf> {
    Ok(default_data_home()?.join("desktop-settings.json"))
}

fn parse_usize_field(value: &str, label: &str) -> anyhow::Result<usize> {
    value
        .trim()
        .parse::<usize>()
        .map_err(|_| anyhow::anyhow!("{label} must be a positive integer"))
}
