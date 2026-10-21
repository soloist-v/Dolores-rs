use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryToolIconsRequest {
    pub session_id: String,
    pub origins: Vec<ToolOrigin>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSidecarWindowStateRequest {
    pub state: SidecarWindowSettings,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveDesktopSettingsRequest {
    pub data_home: String,
    pub log_directory: String,
    pub global_stop_hotkey: String,
    pub session_page_size: usize,
    pub workspace_openers: WorkspaceOpenersSettings,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveConfigYamlRequest {
    pub content: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveConfigSettingsRequest {
    pub agent_model_id: String,
    pub agent_rules: Vec<String>,
    pub tools_manifests: Vec<String>,
    pub command_timeout_max_ms: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveCoreConfigRequest {
    pub main_model_id: String,
    pub recovery_model_id: String,
    pub subagent_model_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizeConfigPathRequest {
    pub path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadSubagentTimelineRequest {
    pub child_id: String,
    pub session_db_path: String,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsRequest {
    pub offset: Option<usize>,
    pub limit: Option<usize>,
    pub query: Option<String>,
    pub project_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectRequest {
    pub name: String,
    pub root_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListChildSessionsRequest {
    pub parent_id: String,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadTimelineEntriesRequest {
    pub session_id: String,
    #[serde(default)]
    pub conversation_ids: Vec<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveProviderRequest {
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub icon_data_url: Option<String>,
    pub base_url: String,
    pub key: String,
    #[serde(default)]
    pub api_protocol: ApiProtocol,
    #[serde(default)]
    pub models: Vec<SaveModelRequest>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteProviderRequest {
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveModelRequest {
    #[serde(default)]
    pub web_search: dolores_infra::model::tools::SearchMode,
    pub id: Option<String>,
    pub provider_id: String,
    pub name: String,
    pub api_model: String,
    #[serde(default)]
    pub api_protocol: ApiProtocol,
    pub is_default: bool,
    pub max_retries: usize,
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
    pub max_parallel_tool_calls: Option<usize>,
    pub temperature: Option<f64>,
    #[serde(default = "empty_json_object")]
    pub additional_params_schema: Value,
    #[serde(default = "empty_json_object")]
    pub default_additional_params: Value,
    pub input_modalities: Vec<String>,
    pub output_modalities: Vec<String>,
}

impl SaveModelRequest {
    /// Stamp the request with the owning provider id. Used by
    /// `save_provider` which iterates over template-supplied model
    /// entries; the request struct from the wire doesn't carry the
    /// provider id on each child, so we attach it here.
    pub(in crate::api) fn with_provider_id(mut self, provider_id: String) -> Self {
        self.provider_id = provider_id;
        self
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteModelRequest {
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetDefaultModelRequest {
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveMcpServerRequest {
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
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
    #[serde(default)]
    pub has_auth: bool,
    pub timeout_ms: String,
    pub connect_timeout_ms: String,
    pub tools_include: String,
    pub tools_exclude: String,
    pub allowed_agent_kinds: Vec<String>,
    #[serde(default)]
    pub command_tools_json: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallNodeEnvironmentRequest {
    pub request_id: u64,
    pub name: String,
    pub target_directory: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveNodeEnvironmentRequest {
    pub id: Option<String>,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeEnvironmentIdRequest {
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteMcpServerRequest {
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallMcpServerRequest {
    pub pkg_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionActionRequest {
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInputActionRequest {
    pub session_id: String,
    pub request_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerAgentInputRequest {
    pub session_id: String,
    pub request_id: String,
    pub answer: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSessionModelSettingsRequest {
    pub session_id: String,
    pub model_id: String,
    #[serde(default = "empty_json_object")]
    pub model_additional_params: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSessionResourceRuleRequest {
    pub session_id: String,
    pub resource_kind: String,
    pub target_id: String,
    pub effect: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionResourceRuleRequest {
    pub session_id: String,
    pub resource_kind: String,
    pub target_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSessionWorkspaceRequest {
    pub session_id: String,
    pub opener_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionRequest {
    pub session_id: String,
    #[serde(default)]
    pub delete_workspace: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameSessionRequest {
    pub session_id: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendUserInputRequest {
    pub session_id: Option<String>,
    pub session_context: Option<SidecarCreateSessionContext>,
    pub text: String,
    /// Optional external workspace used only when this request creates a new
    /// session. It is deliberately separate from `references`: selecting a
    /// project configures the session workspace and must not be appended to
    /// the user's prompt.
    pub workspace_dir: Option<String>,
    #[serde(default)]
    pub attachments: Vec<SendUserAttachment>,
    #[serde(default)]
    pub references: Vec<SendUserReference>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionReferencesRequest {
    pub query: Option<String>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
    #[serde(default)]
    pub exclude_session_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListReferenceDirectoryRequest {
    pub path: Option<String>,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenSessionRequest {
    pub session_id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<SendUserAttachment>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetMcpServerEnabledRequest {
    pub id: String,
    pub enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TruncateConversationRequest {
    pub session_id: String,
    /// The conversation row id (the same `id` field exposed on
    /// `SidecarChatItem`) the user clicked reset on. Every row at or
    /// after this id is dropped from the timeline.
    pub start_id: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRuleRequest {
    pub id: i64,
    pub rule: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRuleRequest {
    pub id: i64,
}
