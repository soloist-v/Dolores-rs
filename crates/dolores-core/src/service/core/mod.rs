use super::notify::{ServiceNotification, service_notify, subscribe_service_notify};
use super::response::{AgentLiveStatus, CoreSessionSummary, QueryConversationResp, QueryRuleResp};
use crate::agent::AgentManager;
use crate::agent::cache::StreamCache;
use crate::agent::factory::create_agent;
use crate::config::ConfigTemplateContext;
use crate::database::model::{
    AgentKind, ConversationData, McpServerData, ModelData, ProviderData, RuleData, SessionData,
    SessionStatus, Table, UserInputPendingData, WorkspaceKind,
};
use crate::model::{ModelProfile, create_openai_completion_model};
use crate::service::request::{
    CreateSessionReq, GetUserPendingReq, OpenSessionReq, QueryConversationReq, QueryData,
    QuerySessionReq, SendInputReq, UpdateSessionReq,
};
use crate::storage::{DataHome, SessionStore};
use crate::tools::configured::{LoadToolContext, create_main_tools};
use crate::tools::mcp::McpManager;
use crate::tools::pfs::PfsToolRuntime;
use crate::utils::AsPosixPath;
use crate::utils::paths::current_exe_dir;
use anyhow::{Context, Result, anyhow};
use rig_core::message::UserContent;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;

pub struct CoreService {
    data_home: DataHome,
    agent_manager: AgentManager,
    mcp_manager: Option<McpManager>,
}

impl CoreService {
    pub async fn new(data_home: impl Into<PathBuf>) -> Result<Self> {
        let data_home = data_home.into();
        let data_home = DataHome::open(data_home).await?;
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
            mcp_manager,
        })
    }
}

impl CoreService {
    pub async fn shutdown(&self) {
        let agent_manager = { self.agent_manager.clone() };
        agent_manager.stop_all().await;
    }
    pub fn subscribe(&self) -> broadcast::Receiver<ServiceNotification> {
        subscribe_service_notify()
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
        let mut rules: Vec<String> = RuleData::all(self.data_home.db_pool())
            .await?
            .into_iter()
            .map(|rule| rule.rule)
            .collect();
        rules.extend(crate::config::builtin_agent_rules());
        let agent = create_agent(
            crate::config::DEFAULT_SYSTEM_PROMPT.to_string(),
            crate::config::IDENTITY.to_string(),
            rules,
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
            if let Err(_) = handle.try_send_input(msg) {
                crate::error!("error sending user input");
            }
        }
        service_notify(ServiceNotification::session_changed(sess.id.as_str()));
        Ok(CoreSessionSummary {
            session: sess,
            agent_live_status: AgentLiveStatus::Alive,
        })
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
        let mut rules: Vec<String> = RuleData::all(self.data_home.db_pool())
            .await?
            .into_iter()
            .map(|rule| rule.rule)
            .collect();
        rules.extend(crate::config::builtin_agent_rules());
        let agent = create_agent(
            crate::config::DEFAULT_SYSTEM_PROMPT.to_string(),
            crate::config::IDENTITY.to_string(),
            rules,
            sess.clone(),
            &self.data_home,
            &self.agent_manager,
            None,
            tools,
            true,
        )
        .await?;
        self.agent_manager.spawn(agent)?;
        service_notify(ServiceNotification::session_changed(sess.id.as_str()));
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
        // 这里发送失败之后，比如run正在进行中的时候，就将user input存储到数据库
        if let Err(e) = handle.try_send_input(req.input) {
            UserInputPendingData::new(req.session_id.as_str(), e)
                .upsert(self.data_home.db_pool())
                .await?;
        }
        Ok(())
    }

    pub async fn get_user_pending(
        &self,
        req: GetUserPendingReq,
    ) -> Result<Vec<UserInputPendingData>> {
        UserInputPendingData::user_pending(self.data_home.db_pool(), req.session_id.as_str()).await
    }

    pub async fn update_session(&self, req: UpdateSessionReq) -> Result<SessionData> {
        let mut sess =
            SessionData::find_by_id(self.data_home.db_pool(), req.session_id.as_str()).await?;
        let update_model = sess.current_model_id == req.current_model_id;
        sess.name = req.name;
        sess.current_model_id = req.current_model_id;
        sess.upsert(self.data_home.db_pool()).await?;
        if update_model {
            let model = sess.get_model(self.data_home.db_pool()).await?;
            let profile = ModelProfile::new(
                model.id.clone(),
                model.capabilities.clone(),
                model.max_context_tokens,
                model.max_completion_tokens,
                model.max_parallel_tool_calls,
                model.temperature,
            )?;
            let provider = model.get_provider(self.data_home.db_pool()).await?;
            let model =
                create_openai_completion_model(provider.base_url, provider.key, model.api_model)?;
            if let Some(handle) = self.agent_manager.get(req.session_id.as_str()) {
                handle.set_model(model, profile).await?;
            }
        }
        Ok(sess)
    }

    pub async fn interrupt_session(&self, session_id: &str) -> Result<()> {
        let handle = self
            .agent_manager
            .get(session_id)
            .ok_or_else(|| anyhow!("No active agent for session: {session_id}"))?;
        handle.interrupt().await?;
        service_notify(ServiceNotification::session_changed(session_id));
        Ok(())
    }

    pub fn get_stream_cache(&self, session_id: &str) -> Result<Arc<StreamCache>> {
        let handle = self
            .agent_manager
            .get(session_id)
            .ok_or_else(|| anyhow!("No active agent for session: {session_id}"))?;
        Ok(handle.stream_cache())
    }

    pub async fn get_providers(&self) -> Result<Vec<ProviderData>> {
        let pool = self.data_home.db_pool();
        let res = ProviderData::all(pool).await?;
        Ok(res)
    }

    pub async fn get_models(&self, provider_id: &str) -> Result<Vec<ModelData>> {
        let provider = ProviderData::find_by_id(self.data_home.db_pool(), provider_id).await?;
        let models = provider.models(self.data_home.db_pool()).await?;
        Ok(models)
    }

    pub async fn upsert_provider(&self, provider_data: ProviderData) -> Result<()> {
        provider_data.upsert(self.data_home.db_pool()).await?;
        Ok(())
    }

    pub async fn upsert_model(&self, model_data: ModelData) -> Result<()> {
        let set_default = model_data.is_default;
        let mut model_data = model_data;
        if set_default {
            model_data.is_default = false;
        }
        let model_id = model_data.id.clone();
        model_data.upsert(self.data_home.db_pool()).await?;
        if set_default {
            ModelData::mark_default(self.data_home.db_pool(), &model_id).await?;
        }
        Ok(())
    }

    pub async fn set_default_model(&self, model_id: &str) -> Result<()> {
        ModelData::mark_default(self.data_home.db_pool(), model_id)
            .await
            .map_err(Into::into)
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

    // In CoreService
    pub async fn list_mcp_servers(&self) -> Result<Vec<McpServerData>> {
        let servers = McpServerData::all(self.data_home.db_pool()).await?;
        Ok(servers)
    }
    pub async fn upsert_mcp_server(&self, server: McpServerData) -> Result<()> {
        server.upsert(self.data_home.db_pool()).await?;
        Ok(())
    }
    pub async fn delete_mcp_server(&self, server_id: &str) -> Result<()> {
        let a = McpServerData::find_by_id(self.data_home.db_pool(), server_id).await?;
        a.delete(self.data_home.db_pool()).await?;
        Ok(())
    }

    pub async fn delete_session_with_options(
        &self,
        session_id: &str,
        delete_workspace: bool,
    ) -> Result<()> {
        let sess = SessionData::find_by_id(self.data_home.db_pool(), session_id).await?;
        if let Err(e) = tokio::fs::remove_dir_all(sess.session_dir.as_str()).await {
            crate::error!("Failed to delete session dir: {session_id}: {e}");
        }
        if delete_workspace && sess.workspace_kind == WorkspaceKind::Managed {
            if let Err(e) = tokio::fs::remove_dir_all(sess.workspace_path.as_str()).await {
                crate::error!("Failed to delete session workspace: {e}");
            }
        }
        sess.delete(self.data_home.db_pool()).await
    }

    pub async fn data_home_root(&self) -> PathBuf {
        self.data_home.root().to_path_buf()
    }

    pub async fn query_rules(&self, req: QueryData) -> Result<QueryRuleResp> {
        RuleData::query(self.data_home.db_pool(), &req).await
    }

    pub async fn delete_rule(&self, rule_id: &i64) -> Result<()> {
        let rule = RuleData::find_by_id(self.data_home.db_pool(), rule_id).await?;
        rule.delete(self.data_home.db_pool()).await?;
        Ok(())
    }

    pub async fn upsert_rule(&self, rule_data: RuleData) -> Result<i64> {
        let id = rule_data.upsert(self.data_home.db_pool()).await?;
        Ok(id)
    }
}
