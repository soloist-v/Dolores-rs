use crate::database::model::{ConversationData, ModelData, SessionData, Table};
use crate::model::{
    ModelProfile, create_openai_completion_model, merge_additional_params,
    normalize_additional_params,
};
use crate::service::core::CoreService;
use crate::service::notify::{ServiceNotification, service_notify};
use crate::service::request::{CreateSessionReq, QuerySessionReq, SendInputReq, UpdateSessionReq};
use crate::service::response::{AgentLiveStatus, CoreSessionSummary};
use crate::session::create_or_open_session;
use anyhow::anyhow;
use rig_core::message::UserContent;

impl CoreService {
    pub async fn create_session(
        &self,
        req: CreateSessionReq,
    ) -> anyhow::Result<CoreSessionSummary> {
        crate::info!("{:?}", req);
        let name = req.user_input.as_ref().map(|content| {
            if let UserContent::Text(t) = content.first_ref() {
                let name = t.text.chars().take(25).collect::<String>();
                return name;
            }
            chrono::Local::now().to_string()
        });
        service_notify(ServiceNotification::SessionCreate);
        let (handle, sess) =
            create_or_open_session(None, req.workspace_dir, name, &self.ctx).await?;
        if let Some(msg) = req.user_input {
            if let Err(_) = handle.try_send_input(msg.into_iter().collect()) {
                crate::error!("error sending user input");
            }
        }
        let id = sess.session_id().to_string();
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
        let status = self
            .ctx
            .agent_manager()
            .get(session_id)
            .filter(|handle| handle.alive())
            .map(|_| AgentLiveStatus::Alive)
            .unwrap_or(AgentLiveStatus::Dead);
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
                let agent_live_status = if self
                    .ctx
                    .agent_manager()
                    .get(&session.id)
                    .map(|handle| handle.alive())
                    .unwrap_or(false)
                {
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
        if let Some(handle) = self.ctx.agent_manager().get(req.session_id.as_str()) {
            if let Err(e) = handle.try_send_input(req.user_input) {
                crate::error!("error sending user input: {:?}", e);
                return Err(anyhow::anyhow!("error sending user input"));
            }
            return Ok(());
        }
        let name = req.user_input.first().map(|content| {
            if let UserContent::Text(t) = content {
                let name = t.text.chars().take(25).collect::<String>();
                return name;
            }
            chrono::Local::now().to_string()
        });
        service_notify(ServiceNotification::AgentStartupStarted(
            req.session_id.clone(),
        ));
        let (handle, sess) =
            create_or_open_session(Some(req.session_id), None, name, &self.ctx).await?;
        if let Err(e) = handle.try_send_input(req.user_input) {
            crate::error!("error sending user input: {e:?}");
            return Err(anyhow!("error sending user input"));
        }
        service_notify(ServiceNotification::session_changed(sess.session_id()));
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
                model.max_retries,
                merge_additional_params(
                    &model.default_additional_params,
                    &sess.extra_data.model_additional_params,
                ),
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

    pub async fn update_session_model_settings(
        &self,
        session_id: &str,
        model_id: &str,
        model_additional_params: serde_json::Value,
    ) -> anyhow::Result<SessionData> {
        if session_id.trim().is_empty() {
            return Err(anyhow!("session id is required"));
        }
        if model_id.trim().is_empty() {
            return Err(anyhow!("model id is required"));
        }

        let pool = self.ctx.data_home().db_pool();
        let model = ModelData::find_by_id(pool, model_id.trim()).await?;
        let mut session = SessionData::find_by_id(pool, session_id.trim()).await?;
        session.current_model_id = Some(model.id.clone());
        session.extra_data.model_additional_params =
            normalize_additional_params(&model.additional_params_schema, &model_additional_params);
        session.upsert(pool).await?;

        let profile = ModelProfile::new(
            model.id.clone(),
            model.capabilities.clone(),
            model.max_context_tokens,
            model.max_completion_tokens,
            model.max_parallel_tool_calls,
            model.temperature,
            model.max_retries,
            merge_additional_params(
                &model.default_additional_params,
                &session.extra_data.model_additional_params,
            ),
        )?;
        let provider = model.get_provider(pool).await?;
        let completion_model =
            create_openai_completion_model(provider.base_url, provider.key, model.api_model)?;
        if let Some(handle) = self.ctx.agent_manager().get(session_id.trim()) {
            handle.set_model(completion_model, profile).await?;
        }
        service_notify(ServiceNotification::session_changed(session_id.trim()));
        Ok(session)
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

    pub async fn stop_session(&self, session_id: &str) -> anyhow::Result<()> {
        crate::info!("stop_session: {}", session_id);
        let stop_result = if self.ctx.agent_manager().get(session_id).is_some() {
            self.ctx.agent_manager().stop(session_id).await
        } else {
            Ok(())
        };
        service_notify(ServiceNotification::session_changed(session_id));
        if let Err(error) = stop_result {
            crate::error!("failed to stop session agent: {error:?}");
            return Err(error.context("failed to stop session agent"));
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
        let handle = match self.ctx.agent_manager().get(session_id) {
            None => {
                crate::info!("No active agent for session: {session_id}");
                return Ok(res);
            }
            Some(a) => a,
        };
        match handle.reload_context().await {
            Ok(_) => {
                crate::info!("session reload context");
            }
            Err(e) => {
                crate::error!("error reload context: {}", e);
                return Err(anyhow!("error reload context: {}", e));
            }
        }
        Ok(res)
    }
}
