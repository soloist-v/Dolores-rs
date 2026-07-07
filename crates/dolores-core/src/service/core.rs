use super::event::{DataChangedEvent, DataEntityKind};
use super::notify::ServiceNotification;
use super::response::{AgentLiveStatus, CoreSessionSummary};
use crate::agent::factory::create_agent;
use crate::agent::AgentManager;
use crate::config::ConfigTemplateContext;
use crate::database::model::{
    AgentKind, ConversationData, McpServerData, ModelData, ProviderData, SessionData,
    SessionStatus, Table, WorkspaceKind,
};
use crate::service::request::{
    CreateSessionReq, OpenSessionReq, QueryConversationReq, QueryConversationResp, QuerySessionReq,
    SendInputReq,
};
use crate::storage::{DataHome, SessionStore};
use crate::tools::configured::{create_main_tools, LoadToolContext};
use crate::tools::mcp::McpManager;
use crate::tools::pfs::PfsToolRuntime;
use crate::utils::paths::current_exe_dir;
use crate::utils::AsPosixPath;
use anyhow::{anyhow, Context, Result};
use rig_core::message::UserContent;
use std::path::PathBuf;
use tokio::sync::broadcast;

pub struct CoreService {
    data_home: DataHome,
    agent_manager: AgentManager,
    notifications: broadcast::Sender<ServiceNotification>,
    mcp_manager: Option<McpManager>,
}

impl CoreService {
    pub async fn new(data_home: impl Into<PathBuf>) -> Result<Self> {
        let data_home = data_home.into();
        let data_home = DataHome::open(data_home).await?;
        let (notifications, _) = broadcast::channel(512);
        let mcp_servers = McpServerData::all(data_home.db_pool())
            .await
            .unwrap_or(Vec::new());
        let mcp_manager = match McpManager::connect(mcp_servers).await {
            Ok(a) => Some(a),
            Err(e) => {
                crate::error!("Failed to connect to MCP servers: {}", e);
                None
            }
        };
        Ok(Self {
            data_home,
            agent_manager: AgentManager::new(),
            notifications,
            mcp_manager,
        })
    }
}

impl CoreService {
    pub fn subscribe(&self) -> broadcast::Receiver<ServiceNotification> {
        self.notifications.subscribe()
    }

    /// 根据条件查分页询回话列表，比如主页的回话展示的是主Agent的，但是还是Subagent
    pub async fn get_sessions(&self, req: QuerySessionReq) -> Result<Vec<CoreSessionSummary>> {
        let sessions = SessionData::query(self.data_home.db_pool(), req).await?;
        Ok(sessions
            .into_iter()
            .map(|session| {
                let agent_live_status = if self.agent_manager.get(&session.id).is_some() {
                    AgentLiveStatus::Alive
                } else {
                    AgentLiveStatus::Dead
                };
                CoreSessionSummary {
                    session,
                    agent_live_status,
                }
            })
            .collect())
    }
    pub async fn create_session(&self, req: CreateSessionReq) -> Result<CoreSessionSummary> {
        let mut workspace_kind = WorkspaceKind::Managed;
        let workspace = match req.workspace_dir {
            None => self.data_home.create_workspace().await?,
            Some(w) => {
                workspace_kind = WorkspaceKind::External;
                w
            }
        };
        let name = match req.user_input.as_ref() {
            None => {
                format!(
                    "{:?}{}",
                    workspace.file_name(),
                    chrono::Local::now().to_string()
                )
            }
            Some(content) => 'a: {
                if let UserContent::Text(t) = content.first_ref() {
                    break 'a t.text.clone();
                }
                chrono::Local::now().to_string()
            }
        };
        let sess_store = self.data_home.create_session().await?;
        let now = chrono::Local::now().to_utc();
        let sess = SessionData {
            id: uuid::Uuid::now_v7().to_string(),
            name,
            agent_kind: AgentKind::Main,
            parent_id: None,
            current_model_id: None,
            workspace_path: workspace.as_posix_path(),
            workspace_kind,
            session_dir: sess_store.root().as_posix_path(),
            status: SessionStatus::Ready,
            metadata: Default::default(),
            conversation_path: sess_store.conversation_db().as_posix_path(),
            created_at: now,
            updated_at: now,
        };
        if let Err(e) = sess.upsert(self.data_home.db_pool()).await {
            crate::error!("error creating session data: {}", e);
            drop(sess);
            tokio::fs::remove_dir_all(sess_store.root()).await?;
            if let WorkspaceKind::Managed = workspace_kind {
                tokio::fs::remove_dir_all(workspace).await?;
            }
            return Err(e.into());
        }
        let pfs_runtime = PfsToolRuntime::create(
            workspace.to_path_buf(),
            sess_store.processes_dir().to_path_buf(),
        )
        .await?;
        let ctx = LoadToolContext {
            workspace_path: workspace.as_path(),
            workspace_kind,
            parent_sess_store: &sess_store,
            data_home: &self.data_home,
            agent_manager: &self.agent_manager,
            pfs_runtime: &pfs_runtime,
            mcp_manager: &self.mcp_manager,
            config_context: ConfigTemplateContext {
                workspace: workspace.clone(),
                data_home: self.data_home.root().to_path_buf(),
                session_id: sess.id.to_string(),
                session_dir: sess_store.root().to_path_buf(),
                exe_dir: current_exe_dir()?,
                private_dir: sess_store.private_dir().root().to_path_buf(),
                this_dir: PathBuf::new(),
            },
        };
        let tools = create_main_tools(&ctx).await?;
        let agent = create_agent(
            crate::config::DEFAULT_SYSTEM_PROMPT.to_string(),
            crate::config::IDENTITY.to_string(),
            crate::config::builtin_agent_rules(),
            sess.clone(),
            &self.data_home,
            &self.agent_manager,
            Some(sess_store),
            tools,
            true,
        )
        .await?;
        let handle = self.agent_manager.spawn(agent)?;
        if let Some(msg) = req.user_input {
            handle.send_input(msg).await?;
        }
        Ok(CoreSessionSummary {
            session: sess,
            agent_live_status: AgentLiveStatus::Alive,
        })
    }

    pub async fn send_input(&self, req: SendInputReq) -> Result<()> {
        let handle = self
            .agent_manager
            .get(req.session_id.as_str())
            .with_context(|| "agent not found")?;
        handle.send_input(req.input).await?;
        Ok(())
    }

    pub async fn open_session(&self, req: OpenSessionReq) -> Result<CoreSessionSummary> {
        let sess =
            SessionData::find_by_id(self.data_home.db_pool(), req.session_id.as_str()).await?;
        let sess_store = SessionStore::create(sess.id.clone(), sess.session_dir.as_str()).await?;
        let workspace = std::path::Path::new(sess.workspace_path.as_str());
        let pfs_runtime = PfsToolRuntime::create(
            workspace.to_path_buf(),
            sess_store.processes_dir().to_path_buf(),
        )
        .await?;
        let ctx = LoadToolContext {
            workspace_path: workspace,
            workspace_kind: sess.workspace_kind,
            parent_sess_store: &sess_store,
            data_home: &self.data_home,
            agent_manager: &self.agent_manager,
            pfs_runtime: &pfs_runtime,
            mcp_manager: &self.mcp_manager,
            config_context: ConfigTemplateContext {
                workspace: workspace.to_path_buf(),
                data_home: self.data_home.root().to_path_buf(),
                session_id: sess.id.to_string(),
                session_dir: std::path::Path::new(sess.session_dir.as_str()).to_path_buf(),
                exe_dir: current_exe_dir()?,
                private_dir: sess_store.private_dir().root().to_path_buf(),
                this_dir: PathBuf::new(),
            },
        };
        let tools = create_main_tools(&ctx).await?;
        let agent = create_agent(
            crate::config::DEFAULT_SYSTEM_PROMPT.to_string(),
            crate::config::IDENTITY.to_string(),
            crate::config::builtin_agent_rules(),
            sess.clone(),
            &self.data_home,
            &self.agent_manager,
            None,
            tools,
            true,
        )
        .await?;
        self.agent_manager.spawn(agent)?;
        self.notify_session_changed(&sess.id, Some("open_workspace_session"));
        Ok(CoreSessionSummary {
            session: sess,
            agent_live_status: AgentLiveStatus::Alive,
        })
    }

    pub async fn interrupt_session(&self, session_id: &str) -> Result<()> {
        let handle = self
            .agent_manager
            .get(session_id)
            .ok_or_else(|| anyhow!("No active agent for session: {session_id}"))?;
        handle.interrupt().await?;
        self.notify_session_changed(session_id, Some("interrupt_session"));
        self.notify_timeline_changed(session_id, Some("interrupt_session"));
        Ok(())
    }

    pub async fn get_providers(&self) -> Result<Vec<ProviderData>> {
        let res = ProviderData::all().await?;
        Ok(res)
    }

    pub async fn get_models(&self, provider_id: &str) -> Result<Vec<ModelData>> {
        let provider = ProviderData::find_by_id(self.data_home.db_pool(), provider_id).await?;
        let models = provider.models().await?;
        Ok(models)
    }

    pub async fn upsert_provider(&self, provider_data: ProviderData) -> Result<()> {
        provider_data.upsert(self.data_home.db_pool()).await?;
        Ok(())
    }

    pub async fn upsert_model(&self, model_data: ModelData) -> Result<()> {
        model_data.upsert(self.data_home.db_pool()).await?;
        Ok(())
    }

    pub async fn del_provider(&self, provider_id: &str) -> Result<()> {
        ProviderData::find_by_id(self.data_home.db_pool(), provider_id)
            .await?
            .delete(self.data_home.db_pool())
            .await?;
        Ok(())
    }

    pub async fn del_model(&self, model_id: &str) -> Result<()> {
        ModelData::find_by_id(self.data_home.db_pool(), model_id)
            .await?
            .delete(self.data_home.db_pool())
            .await?;
        Ok(())
    }

    pub async fn query_conversation(
        &self,
        req: QueryConversationReq,
    ) -> Result<QueryConversationResp> {
        let sess =
            SessionData::find_by_id(self.data_home.db_pool(), req.session_id.as_str()).await?;
        let sess_store = SessionStore::create(sess.id.clone(), sess.session_dir.as_str()).await?;
        let res = ConversationData::query(sess_store.conversation_pool(), req).await?;
        Ok(res)
    }

    pub async fn shutdown(&self) {
        let agent_manager = { self.agent_manager.clone() };
        agent_manager.stop_all().await;
    }

    fn notify_data_changed(&self, event: DataChangedEvent) {
        let _ = self
            .notifications
            .send(ServiceNotification::DataChanged(event));
    }

    fn notify_session_changed(&self, session_id: &str, reason: Option<&str>) {
        self.notify_data_changed(DataChangedEvent {
            session_id: Some(session_id.to_string()),
            entity_kind: DataEntityKind::Session,
            entity_id: Some(session_id.to_string()),
            seq: None,
            reason: reason.map(ToString::to_string),
        });
        self.notify_data_changed(DataChangedEvent {
            session_id: Some(session_id.to_string()),
            entity_kind: DataEntityKind::SessionList,
            entity_id: None,
            seq: None,
            reason: reason.map(ToString::to_string),
        });
    }

    fn notify_timeline_changed(&self, session_id: &str, reason: Option<&str>) {
        self.notify_data_changed(DataChangedEvent {
            session_id: Some(session_id.to_string()),
            entity_kind: DataEntityKind::Timeline,
            entity_id: None,
            seq: None,
            reason: reason.map(ToString::to_string),
        });
    }
}
