pub mod config;
pub mod mcp;
pub mod session;
pub mod tools;

use super::notify::{ServiceNotification, subscribe_service_notify};
use super::response::{QueryConversationResp, QueryRuleResp};
use crate::agent::cache::StreamCache;
use crate::database::model::{
    ConversationData, McpServerData, ModelData, ProviderData, RuleData, SessionData, Table,
    UserInputPendingData, WorkspaceKind,
};
use crate::global::GlobalContext;
use crate::service::request::{GetUserPendingReq, QueryConversationReq, QueryData};
use crate::service::session_resource::{
    self, SessionResourceKind, SessionResourceRule, SessionRuleEffect,
};
use crate::storage::DataHome;
use anyhow::{Result, anyhow};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;

pub struct CoreService {
    ctx: GlobalContext,
}

impl CoreService {
    pub async fn new(data_home: impl Into<PathBuf>) -> Result<Self> {
        let data_home = data_home.into();
        let data_home = DataHome::open(data_home).await?;
        Ok(Self {
            ctx: GlobalContext::new(data_home),
        })
    }
}

impl CoreService {
    pub async fn shutdown(&self) {
        let agent_manager = { self.ctx.agent_manager().clone() };
        agent_manager.stop_all().await;
    }
    pub fn subscribe(&self) -> broadcast::Receiver<ServiceNotification> {
        subscribe_service_notify()
    }

    pub async fn get_user_pending(
        &self,
        req: GetUserPendingReq,
    ) -> Result<Vec<UserInputPendingData>> {
        UserInputPendingData::user_pending(self.ctx.data_home().db_pool(), req.session_id.as_str())
            .await
    }

    pub fn get_stream_cache(&self, session_id: &str) -> Result<Arc<StreamCache>> {
        let handle = self
            .ctx
            .agent_manager()
            .get(session_id)
            .ok_or_else(|| anyhow!("No active agent for session: {session_id}"))?;
        Ok(handle.stream_cache())
    }

    pub async fn get_providers(&self) -> Result<Vec<ProviderData>> {
        let pool = self.ctx.data_home().db_pool();
        let res = ProviderData::all(pool).await?;
        Ok(res)
    }

    pub async fn get_models(&self, provider_id: &str) -> Result<Vec<ModelData>> {
        let provider =
            ProviderData::find_by_id(self.ctx.data_home().db_pool(), provider_id).await?;
        let models = provider.models(self.ctx.data_home().db_pool()).await?;
        Ok(models)
    }

    pub async fn upsert_provider(&self, provider_data: ProviderData) -> Result<()> {
        provider_data.upsert(self.ctx.data_home().db_pool()).await?;
        Ok(())
    }

    pub async fn upsert_model(&self, model_data: ModelData) -> Result<()> {
        let set_default = model_data.is_default;
        let mut model_data = model_data;
        if set_default {
            model_data.is_default = false;
        }
        let model_id = model_data.id.clone();
        model_data.upsert(self.ctx.data_home().db_pool()).await?;
        if set_default {
            ModelData::mark_default(self.ctx.data_home().db_pool(), &model_id).await?;
        }
        Ok(())
    }

    pub async fn set_default_model(&self, model_id: &str) -> Result<()> {
        ModelData::mark_default(self.ctx.data_home().db_pool(), model_id)
            .await
            .map_err(Into::into)
    }

    pub async fn del_provider(&self, provider_id: &str) -> Result<()> {
        ProviderData::find_by_id(self.ctx.data_home().db_pool(), provider_id)
            .await?
            .delete(self.ctx.data_home().db_pool())
            .await?;
        Ok(())
    }

    pub async fn del_model(&self, model_id: &str) -> Result<()> {
        ModelData::find_by_id(self.ctx.data_home().db_pool(), model_id)
            .await?
            .delete(self.ctx.data_home().db_pool())
            .await?;
        Ok(())
    }

    pub async fn query_conversation(
        &self,
        req: QueryConversationReq,
    ) -> Result<QueryConversationResp> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), req.session_id.as_str())
            .await?;
        let sess_store = self.ctx.data_home().open_session(sess.id.as_str()).await?;
        let res = ConversationData::query(sess_store.conversation_pool(), req).await?;
        Ok(res)
    }

    pub async fn query_latest_conversation(
        &self,
        session_id: &str,
        limit: usize,
    ) -> Result<QueryConversationResp> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let sess_store = self.ctx.data_home().open_session(sess.id.as_str()).await?;
        Ok(ConversationData::query_latest(sess_store.conversation_pool(), limit).await?)
    }

    pub async fn query_conversation_before(
        &self,
        session_id: &str,
        before_id: i64,
        limit: usize,
    ) -> Result<QueryConversationResp> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let sess_store = self.ctx.data_home().open_session(sess.id.as_str()).await?;
        Ok(
            ConversationData::query_before(sess_store.conversation_pool(), before_id, limit)
                .await?,
        )
    }

    pub async fn get_tool_call_result(
        &self,
        session_id: &str,
        start_id: i64,
        tool_call_id: &str,
    ) -> Result<Option<ConversationData>> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let sess_store = self.ctx.data_home().open_session(sess.id.as_str()).await?;
        let res = ConversationData::find_tool_result(
            sess_store.conversation_pool(),
            start_id,
            tool_call_id,
        )
        .await?;
        Ok(res)
    }

    // In CoreService
    pub async fn list_mcp_servers(&self) -> Result<Vec<McpServerData>> {
        let servers = McpServerData::all(self.ctx.data_home().db_pool()).await?;
        Ok(servers)
    }
    pub async fn upsert_mcp_server(&self, server: McpServerData) -> Result<()> {
        server.upsert(self.ctx.data_home().db_pool()).await?;
        Ok(())
    }
    pub async fn set_mcp_server_enabled(&self, server_id: &str, enabled: bool) -> Result<()> {
        let mut server =
            McpServerData::find_by_id(self.ctx.data_home().db_pool(), server_id).await?;
        server.enabled = enabled;
        server.upsert(self.ctx.data_home().db_pool()).await?;
        Ok(())
    }
    pub async fn delete_mcp_server(&self, server_id: &str) -> Result<()> {
        let a = McpServerData::find_by_id(self.ctx.data_home().db_pool(), server_id).await?;
        a.delete(self.ctx.data_home().db_pool()).await?;
        Ok(())
    }

    pub async fn list_session_resource_rules(
        &self,
        session_id: &str,
        kind: SessionResourceKind,
    ) -> Result<Vec<SessionResourceRule>> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        session_resource::list_rules(self.ctx.data_home().db_pool(), session_id, kind).await
    }

    pub async fn upsert_session_resource_rule(
        &self,
        session_id: &str,
        kind: SessionResourceKind,
        target_id: &str,
        effect: SessionRuleEffect,
    ) -> Result<()> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        session_resource::upsert_rule(
            self.ctx.data_home().db_pool(),
            session_id,
            kind,
            target_id,
            effect,
        )
        .await
    }

    pub async fn delete_session_resource_rule(
        &self,
        session_id: &str,
        kind: SessionResourceKind,
        target_id: &str,
    ) -> Result<()> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        session_resource::delete_rule(self.ctx.data_home().db_pool(), session_id, kind, target_id)
            .await
    }

    pub async fn delete_session_with_options(
        &self,
        session_id: &str,
        delete_workspace: bool,
    ) -> Result<()> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        if let Err(e) = tokio::fs::remove_dir_all(sess.session_dir.as_str()).await {
            crate::error!("Failed to delete session dir: {session_id}: {e}");
        }
        if delete_workspace && sess.workspace_kind == WorkspaceKind::Managed {
            if let Err(e) = tokio::fs::remove_dir_all(sess.workspace_path.as_str()).await {
                crate::error!("Failed to delete session workspace: {e}");
            }
        }
        if let Some(handle) = self.ctx.agent_manager().get(sess.id.as_str()) {
            handle.stop().await?;
        }
        crate::service::session::delete_with_resource_rules(
            self.ctx.data_home().db_pool(),
            &sess.id,
        )
        .await
    }

    pub async fn data_home_root(&self) -> PathBuf {
        self.ctx.data_home().root().to_path_buf()
    }

    pub async fn query_rules(&self, req: QueryData) -> Result<QueryRuleResp> {
        RuleData::query(self.ctx.data_home().db_pool(), &req).await
    }

    pub async fn delete_rule(&self, rule_id: &i64) -> Result<()> {
        let rule = RuleData::find_by_id(self.ctx.data_home().db_pool(), rule_id).await?;
        rule.delete(self.ctx.data_home().db_pool()).await?;
        Ok(())
    }

    pub async fn upsert_rule(&self, rule_data: RuleData) -> Result<i64> {
        let id = rule_data.upsert(self.ctx.data_home().db_pool()).await?;
        Ok(id)
    }
}
