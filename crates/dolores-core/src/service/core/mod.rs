mod config;
mod session;

use super::notify::{ServiceNotification, subscribe_service_notify};
use super::response::{QueryConversationResp, QueryRuleResp};
use crate::agent::AgentManager;
use crate::agent::cache::StreamCache;
use crate::database::model::{
    ConversationData, McpServerData, ModelData, ProviderData, RuleData, SessionData, Table,
    UserInputPendingData, WorkspaceKind,
};
use crate::service::request::{GetUserPendingReq, QueryConversationReq, QueryData};
use crate::storage::{DataHome, SessionStore};
use crate::tools::mcp::McpManager;
use anyhow::{Result, anyhow};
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
        let mcp_servers = match McpServerData::all(data_home.db_pool()).await {
            Ok(a) => a,
            Err(e) => {
                crate::error!("McpServerData::all error: {}", e);
                Vec::new()
            }
        };
        crate::info!("McpServers: {:?}", &mcp_servers);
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

    pub async fn get_user_pending(
        &self,
        req: GetUserPendingReq,
    ) -> Result<Vec<UserInputPendingData>> {
        UserInputPendingData::user_pending(self.data_home.db_pool(), req.session_id.as_str()).await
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

    pub async fn get_tool_call_result(
        &self,
        session_id: &str,
        start_id: i64,
        tool_call_id: &str,
    ) -> Result<Option<ConversationData>> {
        let sess = SessionData::find_by_id(self.data_home.db_pool(), session_id).await?;
        let sess_store = SessionStore::create(sess.id.clone(), sess.session_dir.as_str()).await?;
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
        if let Some(handle) = self.agent_manager.get(sess.id.as_str()) {
            handle.stop().await?;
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
