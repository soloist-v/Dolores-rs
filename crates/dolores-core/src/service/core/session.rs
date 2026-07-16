use crate::agent::factory::create_agent;
use crate::database::model::{ConversationData, RuleData, SessionData, Table};
use crate::model::{ModelProfile, create_openai_completion_model};
use crate::service::core::CoreService;
use crate::service::notify::{ServiceNotification, service_notify};
use crate::service::request::{CreateSessionReq, QuerySessionReq, SendInputReq, UpdateSessionReq};
use crate::service::response::{AgentLiveStatus, CoreSessionSummary};
use crate::session::create_session;
use crate::tools::toolset::{ToolSet, ToolSetBuilder};
use anyhow::anyhow;

impl CoreService {
    pub async fn create_session(
        &self,
        req: CreateSessionReq,
    ) -> anyhow::Result<CoreSessionSummary> {
        crate::info!("{:?}", req);
        let sess = create_session(
            req.workspace_dir,
            req.user_input,
            &self.ctx.data_home(),
            &self.ctx.agent_manager(),
            self.ctx.session_manager().clone(),
        )
        .await?;
        let id = sess.id().to_string();
        self.ctx
            .session_manager()
            .insert(sess.id().to_string(), sess);
        service_notify(ServiceNotification::session_changed(id.as_str()));
        let sess_data =
            SessionData::find_by_id(self.ctx.data_home().db_pool(), id.as_str()).await?;
        Ok(CoreSessionSummary {
            session: sess_data,
            agent_live_status: AgentLiveStatus::Alive,
        })
    }

    pub async fn get_session(&self, session_id: &str) -> anyhow::Result<CoreSessionSummary> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let status = match self.ctx.session_manager().get(session_id) {
            None => AgentLiveStatus::Dead,
            Some(sess) => {
                if sess.agent_handle().alive() {
                    AgentLiveStatus::Alive
                } else {
                    AgentLiveStatus::Dead
                }
            }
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
        let sessions = SessionData::query(self.ctx.data_home().db_pool(), req).await?;
        Ok(sessions
            .into_iter()
            .map(|session| {
                let agent_live_status = if self.ctx.agent_manager().get(&session.id).is_some() {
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
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), req.session_id.as_str())
            .await?;
        if let Some(handle) = self.ctx.agent_manager().get(req.session_id.as_str()) {
            if let Some(msg) = req.user_input {
                if let Err(e) = handle.try_send_input(msg.into_iter().collect()) {
                    crate::error!("error sending user input: {:?}", e);
                    return Err(anyhow::anyhow!("error sending user input"));
                }
            }
            return Ok(());
        }
        let opt = ToolSetBuilder {
            session_id: req.session_id.clone(),
            agent_manager: self.ctx.agent_manager().clone(),
            data_home: self.ctx.data_home().clone(),
        };
        let toolset = ToolSet::create(opt).await?;
        let tools = toolset.create_main_tools().await?;
        let mut rules: Vec<String> = RuleData::all(self.ctx.data_home().db_pool())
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
            &self.ctx.data_home(),
            &self.ctx.agent_manager(),
            None,
            tools,
            true,
        )
        .await?;
        let sess_manager = self.ctx.session_manager().clone();
        let id = agent.id().to_string();
        let handle = self.ctx.agent_manager().spawn(
            agent,
            Some(Box::new(move || {
                sess_manager.remove(id.as_str());
            })),
        )?;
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
            SessionData::find_by_id(self.ctx.data_home().db_pool(), req.session_id.as_str())
                .await?;
        let update_model = sess.current_model_id == req.current_model_id;
        sess.name = req.name;
        sess.current_model_id = req.current_model_id;
        sess.upsert(self.ctx.data_home().db_pool()).await?;
        if update_model {
            let model = sess.get_model(self.ctx.data_home().db_pool()).await?;
            let profile = ModelProfile::new(
                model.id.clone(),
                model.capabilities.clone(),
                model.max_context_tokens,
                model.max_completion_tokens,
                model.max_parallel_tool_calls,
                model.temperature,
            )?;
            let provider = model.get_provider(self.ctx.data_home().db_pool()).await?;
            let model =
                create_openai_completion_model(provider.base_url, provider.key, model.api_model)?;
            if let Some(handle) = self.ctx.agent_manager().get(req.session_id.as_str()) {
                handle.set_model(model, profile).await?;
            }
        }
        Ok(sess)
    }

    pub async fn interrupt_session(&self, session_id: &str) -> anyhow::Result<()> {
        crate::info!("interrupt_session: {}", session_id);
        let handle = self
            .ctx
            .agent_manager()
            .get(session_id)
            .ok_or_else(|| anyhow!("No active agent for session: {session_id}"))?;
        handle.interrupt().await?;
        service_notify(ServiceNotification::session_changed(session_id));
        Ok(())
    }

    pub async fn resume_session(&self, session_id: &str) -> anyhow::Result<()> {
        crate::info!("resume_session: {}", session_id);
        let handle = self
            .ctx
            .agent_manager()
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
        let sess_store = self.ctx.data_home().open_session(session_id).await?;
        let res = ConversationData::truncate_last(sess_store.conversation_pool(), start_id).await?;
        Ok(res)
    }
}
