use super::*;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSettingsOverview {
    pub data_home: String,
    pub data_home_resolved: String,
    pub log_directory: String,
    pub log_directory_resolved: String,
    pub global_stop_hotkey: String,
    pub session_page_size: usize,
    pub workspace_openers: WorkspaceOpenersSettings,
    pub desktop_settings_path: String,
    pub config_yaml_path: String,
    pub config_yaml: String,
    pub config_settings: SidecarConfigSettings,
    pub core_config: SidecarCoreConfig,
    pub provider_templates: Vec<SidecarProviderTemplate>,
    pub providers: Vec<SidecarProvider>,
    pub models: Vec<SidecarModel>,
    pub mcp_servers: Vec<SidecarMcpServer>,
    pub rules: Vec<SidecarRule>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarCoreConfig {
    pub main_model_id: String,
    pub recovery_model_id: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SidecarDesktopSettings {
    pub data_home: Option<String>,
    pub log_dir: Option<String>,
    pub global_stop_hotkey: Option<String>,
    #[serde(rename = "sessionPageSize")]
    pub session_page_size: Option<usize>,
    #[serde(rename = "workspaceOpeners")]
    pub workspace_openers: Option<WorkspaceOpenersSettings>,
    #[serde(rename = "sidecarWindow")]
    pub sidecar_window: Option<SidecarWindowSettings>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceOpenersSettings {
    pub default_id: String,
    pub items: Vec<WorkspaceOpenerSettings>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceOpenerSettings {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub command: String,
    pub args: Vec<String>,
    pub icon: String,
    pub enabled: bool,
}

impl Default for WorkspaceOpenersSettings {
    fn default() -> Self {
        default_workspace_openers()
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarWindowSettings {
    pub mode: Option<String>,
    pub main: Option<SidecarWindowBounds>,
    pub main_maximized: Option<bool>,
    pub bubble_position: Option<SidecarWindowPosition>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarWindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// Positions are outer physical coordinates. New dimensions are inner
    /// physical pixels; unmarked legacy dimensions include the window frame.
    #[serde(default)]
    pub size_kind: SidecarWindowSizeKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SidecarWindowSizeKind {
    #[default]
    Outer,
    Inner,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarWindowPosition {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarConfigSettings {
    pub agent_model_id: String,
    pub agent_rules: Vec<String>,
    pub tools_manifests: Vec<String>,
    pub command_timeout_max_ms: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarProvider {
    pub id: String,
    pub name: String,
    pub icon_data_url: Option<String>,
    pub base_url: String,
    pub key: String,
    pub has_key: bool,
    pub api_protocol: ApiProtocol,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarProviderTemplate {
    pub id: String,
    pub name: String,
    pub icon_data_url: Option<String>,
    pub base_urls: Vec<SidecarProviderBaseUrlTemplate>,
    pub api_protocol: ApiProtocol,
    pub models: Vec<SidecarModelTemplate>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarProviderBaseUrlTemplate {
    pub id: String,
    pub label: String,
    pub base_url: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarModelTemplate {
    pub name: String,
    pub api_model: String,
    pub api_protocol: ApiProtocol,
    pub max_retries: usize,
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
    pub max_parallel_tool_calls: usize,
    pub temperature: f64,
    pub additional_params_schema: Value,
    pub default_additional_params: Value,
    pub input_modalities: Vec<String>,
    pub output_modalities: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarModel {
    pub web_search: dolores_infra::model::tools::SearchMode,
    pub id: String,
    pub provider_id: String,
    pub provider_name: String,
    pub name: String,
    pub api_model: String,
    pub api_protocol: ApiProtocol,
    pub is_default: bool,
    pub max_retries: usize,
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
    /// Maximum number of concurrent tool calls. Values up to one disable
    /// parallel execution; `None` is retained for legacy clients.
    pub max_parallel_tool_calls: Option<usize>,
    pub temperature: f64,
    pub additional_params_schema: Value,
    pub default_additional_params: Value,
    pub input_modalities: Vec<String>,
    pub output_modalities: Vec<String>,
    pub modalities: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarMcpServer {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub tags: Vec<String>,
    pub enabled: bool,
    pub transport: String,
    pub command: String,
    pub args: String,
    pub cwd: String,
    pub env_json: String,
    pub url: String,
    pub headers_json: String,
    pub auth: String,
    pub has_auth: bool,
    pub credential_ref: Option<String>,
    pub timeout_ms: String,
    pub connect_timeout_ms: String,
    pub tools_include: String,
    pub tools_exclude: String,
    pub allowed_agent_kinds: Vec<String>,
    pub command_tools_json: String,
    pub home_dir: String,
    pub home_dir_resolved: String,
    pub icon_data_url: Option<String>,
    pub details: String,
}

impl From<&ProviderData> for SidecarProvider {
    fn from(provider: &ProviderData) -> Self {
        let has_key = !provider.key.trim().is_empty();
        SidecarProvider {
            id: provider.id.clone(),
            name: provider.name.clone(),
            icon_data_url: provider_icon_data_url(&provider.icon_data, &provider.icon_media_type),
            base_url: provider.base_url.clone(),
            key: provider.key.clone(),
            has_key,
            api_protocol: provider.api_protocol,
        }
    }
}

impl SidecarModel {
    pub(in crate::api) fn from_record(model: &ModelData, providers: &[ProviderData]) -> Self {
        let provider_name = providers
            .iter()
            .find(|provider| provider.id == model.provider_id)
            .map(|provider| provider.name.clone())
            .unwrap_or_default();
        let input: Vec<String> = model
            .capabilities
            .modalities
            .input
            .iter()
            .map(|m| m.as_str().to_string())
            .collect();
        let output: Vec<String> = model
            .capabilities
            .modalities
            .output
            .iter()
            .map(|m| m.as_str().to_string())
            .collect();
        let modalities = format!(
            "input: {} · output: {}",
            input.join(", "),
            output.join(", ")
        );
        SidecarModel {
            id: model.id.clone(),
            provider_id: model.provider_id.clone(),
            provider_name,
            name: model.name.clone(),
            api_model: model.api_model.clone(),
            api_protocol: model.api_protocol,
            is_default: model.is_default,
            max_retries: model.max_retries,
            max_context_tokens: model.max_context_tokens,
            max_completion_tokens: model.max_completion_tokens,
            web_search: model.capabilities.web_search,
            input_modalities: input,
            output_modalities: output,
            modalities,
            max_parallel_tool_calls: Some(model.max_parallel_tool_calls.max(1)),
            temperature: model.temperature,
            additional_params_schema: model.additional_params_schema.clone(),
            default_additional_params: model.default_additional_params.clone(),
        }
    }
}

impl SidecarMcpServer {
    pub(in crate::api) fn from_installed(
        server: &InstalledMcpServer,
        data_home: &Path,
    ) -> anyhow::Result<Self> {
        let mcp_root = data_home.join("mcp-servers");
        let home_dir_resolved = server.registration.resolve_home_dir(data_home, &mcp_root)?;
        let icon_data_url = server
            .manifest
            .resolve_icon_path(&home_dir_resolved)
            .ok()
            .flatten()
            .and_then(|path| load_mcp_icon_data_url(&home_dir_resolved, &path));
        let (
            transport,
            command,
            args,
            cwd,
            env_json,
            url,
            headers_json,
            has_auth,
            command_tools_json,
        ) = match &server.manifest.server {
            McpServerSpec::Stdio(config) => (
                "stdio".to_string(),
                config.program.clone(),
                config.args.join("\n"),
                config.cwd.clone().unwrap_or_default(),
                serde_json::to_string_pretty(&config.env)?,
                String::new(),
                "{}".to_string(),
                false,
                "[]".to_string(),
            ),
            McpServerSpec::StreamableHttp(config) | McpServerSpec::Sse(config) => (
                if matches!(&server.manifest.server, McpServerSpec::Sse(_)) {
                    "sse"
                } else {
                    "streamable_http"
                }
                .to_string(),
                String::new(),
                String::new(),
                String::new(),
                "{}".to_string(),
                config.url.clone(),
                serde_json::to_string_pretty(&config.headers)?,
                config.credential.is_some(),
                "[]".to_string(),
            ),
            McpServerSpec::Command(config) => (
                "command".to_string(),
                config.program.clone(),
                config.base_args.join("\n"),
                config.cwd.clone().unwrap_or_default(),
                serde_json::to_string_pretty(&config.env)?,
                String::new(),
                "{}".to_string(),
                false,
                serde_json::to_string_pretty(&config.tools)?,
            ),
        };
        let details = if matches!(transport.as_str(), "streamable_http" | "sse") {
            url.clone()
        } else {
            [command.clone(), args.replace('\n', " ")]
                .into_iter()
                .filter(|value| !value.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        Ok(Self {
            id: server.registration.id.clone(),
            name: server.manifest.name.clone(),
            description: server.manifest.description.clone(),
            version: server.manifest.version.clone(),
            tags: server.manifest.tags.clone(),
            enabled: server.registration.enabled,
            transport,
            command,
            args,
            cwd,
            env_json,
            url,
            headers_json,
            auth: String::new(),
            has_auth,
            credential_ref: match &server.manifest.server { McpServerSpec::StreamableHttp(c) | McpServerSpec::Sse(c) => c.credential.clone(), _ => None },
            timeout_ms: server
                .registration
                .client
                .request_timeout_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            connect_timeout_ms: server
                .registration
                .client
                .connect_timeout_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            tools_include: server.registration.tools_include.join("\n"),
            tools_exclude: server.registration.tools_exclude.join("\n"),
            allowed_agent_kinds: server
                .registration
                .allowed_agent_kinds
                .iter()
                .map(|kind| kind.as_ref().to_string())
                .collect(),
            command_tools_json,
            home_dir: server.registration.home_dir.clone(),
            home_dir_resolved: display_path(home_dir_resolved),
            icon_data_url,
            details,
        })
    }
}

impl SidecarConfigSettings {
    pub(in crate::api) fn from_yaml(config: &str) -> Self {
        Self {
            agent_model_id: config_model_id(config, &["agent", "model"]),
            agent_rules: config_list(config, &["agent", "rules"]),
            tools_manifests: config_list(config, &["tools", "manifests"]),
            command_timeout_max_ms: config_string(config, &["tools", "command_timeout_max_ms"]),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarRule {
    pub id: i64,
    pub rule: String,
}

impl From<RuleData> for SidecarRule {
    fn from(rule: RuleData) -> Self {
        Self {
            id: rule.id,
            rule: rule.rule,
        }
    }
}
