use super::*;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSession {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub workspace: String,
    pub updated_at: String,
    pub status: String,
    pub agent_live_status: String,
    pub preview: String,
    pub current_model_id: Option<String>,
    pub model_additional_params: Value,
    pub latest_usage: Option<Value>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarProject {
    pub id: String,
    pub name: String,
    pub root_path: Option<String>,
    pub is_default: bool,
    pub latest_session_updated_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSessionPage {
    pub items: Vec<SidecarSession>,
    pub offset: usize,
    pub has_more: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarChildSessionPage {
    pub items: Vec<SidecarChildSession>,
    pub offset: usize,
    pub has_more: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarChildSession {
    pub id: String,
    pub title: String,
    pub workspace: String,
    pub updated_at: String,
    pub status: String,
    pub agent_live_status: String,
    pub preview: String,
    pub agent_kind: String,
    pub current_model_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSessionModelSettings {
    pub model_id: Option<String>,
    pub model_additional_params: Value,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSessionResourceSettings {
    pub mcp_rules: Vec<SidecarSessionResourceRule>,
    pub mcp_servers: Vec<SidecarSessionResourceItem>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSessionResourceRule {
    pub target_id: String,
    pub effect: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSessionResourceItem {
    pub id: String,
    pub name: String,
    pub details: String,
    pub globally_available: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarDeleteSessionResult {
    pub deleted: bool,
    pub cleanup_errors: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarCreateSessionContext {
    pub project: Option<SidecarProjectContext>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SidecarProjectContext {
    Existing {
        #[serde(rename = "projectId")]
        project_id: String,
    },
    Draft {
        name: String,
        #[serde(rename = "rootPath")]
        root_path: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendUserAttachment {
    pub kind: String,
    pub source: String,
    pub label: String,
    pub mime: Option<String>,
    pub path: Option<String>,
    pub data_base64: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendUserReference {
    pub kind: String,
    pub label: String,
    pub session_id: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSessionReferencePage {
    pub items: Vec<SidecarSessionReference>,
    pub offset: usize,
    pub has_more: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarSessionReference {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub workspace: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarReferenceDirectoryPage {
    pub current_path: String,
    pub parent_path: Option<String>,
    pub entries: Vec<SidecarReferenceDirectoryEntry>,
    pub offset: usize,
    pub has_more: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarReferenceDirectoryEntry {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub size: Option<u64>,
    pub modified_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendUserInputResponse {
    pub session: SidecarSession,
    pub sessions: Vec<SidecarSession>,
    pub timeline: Vec<SidecarChatItem>,
    pub timeline_older_cursor: Option<String>,
    pub status: String,
    pub final_answer: Option<String>,
}

impl From<&SessionData> for SidecarSession {
    fn from(session: &SessionData) -> Self {
        let updated_at = session
            .updated_at
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let title = fallback_session_title(session);
        SidecarSession {
            id: session.id.clone(),
            project_id: session.project_id.clone(),
            title,
            workspace: session.workspace_path.clone(),
            updated_at,
            status: session.status.as_ref().to_string(),
            agent_live_status: AgentLiveStatus::Dead.as_str().to_string(),
            preview: String::new(),
            current_model_id: session.current_model_id.clone(),
            model_additional_params: session
                .extra_data
                .model_additional_params
                .as_object()
                .cloned()
                .map(Value::Object)
                .unwrap_or_else(empty_json_object),
            latest_usage: session.latest_usage_json.as_ref().map(|usage| json!(usage)),
        }
    }
}

impl From<ProjectData> for SidecarProject {
    fn from(project: ProjectData) -> Self {
        Self {
            is_default: project.id == DEFAULT_PROJECT_ID,
            id: project.id,
            name: project.name,
            root_path: project.root_path,
            latest_session_updated_at: None,
        }
    }
}

impl From<CoreSessionSummary> for SidecarSession {
    fn from(summary: CoreSessionSummary) -> Self {
        let mut session = SidecarSession::from(&summary.session);
        session.agent_live_status = summary.agent_live_status.as_str().to_string();
        session
    }
}
