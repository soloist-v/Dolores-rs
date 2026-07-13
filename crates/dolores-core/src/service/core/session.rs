use crate::agent::factory::create_agent;
use crate::config::ConfigTemplateContext;
use crate::database::model::{
    AgentKind, ConversationData, RuleData, SessionData, SessionStatus, Table, WorkspaceKind,
};
use crate::model::{ModelProfile, create_openai_completion_model};
use crate::service::core::CoreService;
use crate::service::notify::{ServiceNotification, service_notify};
use crate::service::request::{CreateSessionReq, QuerySessionReq, SendInputReq, UpdateSessionReq};
use crate::service::response::{AgentLiveStatus, CoreSessionSummary};
use crate::storage::SessionStore;
use crate::tools::configured::{LoadToolContext, create_main_tools};
use crate::tools::mcp::create_mcp_tools;
use crate::tools::pfs::PfsToolRuntime;
use crate::utils::AsPosixPath;
use crate::utils::paths::current_exe_dir;
use anyhow::anyhow;
use rig_core::message::UserContent;
use std::path::PathBuf;

impl CoreService {
    pub async fn create_session(
        &self,
        req: CreateSessionReq,
    ) -> anyhow::Result<CoreSessionSummary> {
        crate::info!("{:?}", req);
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
            id: sess_store.session_id().to_string(),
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
        let mut tools = create_main_tools(&ctx).await?;
        let mcp_tools = create_mcp_tools(self.data_home.db_pool(), &ctx.config_context).await;
        if let Err(e) = tools.merge(mcp_tools) {
            crate::error!("error adding tools: {}", e);
        }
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
            if let Err(_) = handle.try_send_input(msg.into_iter().collect()) {
                crate::error!("error sending user input");
            }
        }
        service_notify(ServiceNotification::session_changed(sess.id.as_str()));
        Ok(CoreSessionSummary {
            session: sess,
            agent_live_status: AgentLiveStatus::Alive,
        })
    }

    pub async fn get_session(&self, session_id: &str) -> anyhow::Result<CoreSessionSummary> {
        let sess = SessionData::find_by_id(self.data_home.db_pool(), session_id).await?;
        let status = match self.agent_manager.get(session_id) {
            None => AgentLiveStatus::Dead,
            Some(_) => AgentLiveStatus::Alive,
        };
        Ok(CoreSessionSummary {
            session: sess,
            agent_live_status: status,
        })
    }

    /// 根据条件查分页询回话列表，比如主页的回话展示的是主Agent的，但是还是Subagent
    pub async fn get_sessions(
        &self,
        req: QuerySessionReq,
    ) -> anyhow::Result<Vec<CoreSessionSummary>> {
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

    pub async fn send_input(&self, req: SendInputReq) -> anyhow::Result<()> {
        crate::info!("{:?}", req);
        let sess =
            SessionData::find_by_id(self.data_home.db_pool(), req.session_id.as_str()).await?;
        if let Some(handle) = self.agent_manager.get(req.session_id.as_str()) {
            if let Some(msg) = req.user_input {
                if let Err(e) = handle.try_send_input(msg.into_iter().collect()) {
                    crate::error!("error sending user input: {:?}", e);
                    return Err(anyhow::anyhow!("error sending user input"));
                }
            }
            return Ok(());
        }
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
        let mut tools = create_main_tools(&ctx).await?;
        let mcp_tools = create_mcp_tools(self.data_home.db_pool(), &ctx.config_context).await;
        if let Err(e) = tools.merge(mcp_tools) {
            crate::error!("error adding tools: {}", e);
        }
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
        let handle = self.agent_manager.spawn(agent)?;
        if let Some(msg) = req.user_input {
            if let Err(_) = handle.try_send_input(msg.into_iter().collect()) {
                crate::error!("error sending user input");
            }
        }
        service_notify(ServiceNotification::session_changed(sess.id.as_str()));
        Ok(())
    }

    pub async fn update_session(&self, req: UpdateSessionReq) -> anyhow::Result<SessionData> {
        crate::info!("{:?}", req);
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

    pub async fn interrupt_session(&self, session_id: &str) -> anyhow::Result<()> {
        crate::info!("interrupt_session: {}", session_id);
        let handle = self
            .agent_manager
            .get(session_id)
            .ok_or_else(|| anyhow!("No active agent for session: {session_id}"))?;
        handle.interrupt().await?;
        service_notify(ServiceNotification::session_changed(session_id));
        Ok(())
    }

    pub async fn resume_session(&self, session_id: &str) -> anyhow::Result<()> {
        crate::info!("resume_session: {}", session_id);
        let handle = self
            .agent_manager
            .get(session_id)
            .ok_or_else(|| anyhow!("No active agent for session: {session_id}"))?;
        match handle.try_send_input(Vec::new()) {
            Ok(_) => {
                crate::info!("session resumed");
            }
            Err(_) => {
                crate::error!("error sending resumed session");
                return Err(anyhow!("error sending resumed session"));
            }
        }
        Ok(())
    }

    pub async fn truncate_session(
        &self,
        session_id: &str,
        start_id: i64,
    ) -> anyhow::Result<Vec<ConversationData>> {
        let sess = SessionData::find_by_id(self.data_home.db_pool(), session_id).await?;
        let sess_store = SessionStore::create(sess.id.clone(), sess.session_dir.as_str()).await?;
        let res = ConversationData::truncate_last(sess_store.conversation_pool(), start_id).await?;
        Ok(res)
    }
}
