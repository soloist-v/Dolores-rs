pub mod input_document;
#[cfg(test)]
mod agent_runtime_tests;
#[cfg(test)]
mod agent_cooperation_tests;
#[cfg(test)]
mod mcp_agent_tests;
mod browser;
pub mod config;
mod conversation_storage;
mod file_changes;
pub mod mcp;
mod mcp_package;
pub mod session;
mod tool_catalog;

use anyhow::{Result, anyhow};
use dolores_infra::database::model::{
    AgentInputRequestData, AgentInputRequestStatus, AgentPlanData, ConversationData,
    McpServerRegistration, ModelData, ProviderData, RuleData, SessionData, Table,
    UserInputPendingData, WorkspaceKind,
};
use dolores_infra::domain::request::{GetUserPendingReq, QueryConversationReq, QueryData};
use dolores_infra::domain::response::{QueryConversationResp, QueryRuleResp};
use dolores_infra::events::notify::{ServiceNotification, subscribe_service_notify};
use dolores_infra::global::GlobalContext;
use dolores_infra::model::normalize_additional_params;
use dolores_infra::session::resource::{
    self as session_resource, SessionResourceKind, SessionResourceRule, SessionRuleEffect,
};
use dolores_infra::storage::DataHome;
use dolores_infra::tools::discovery::{GlobalToolCatalogStore, ToolDirectoryServerMatch};
use dolores_infra::tools::validate_answer;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;

pub struct CoreService {
    ctx: GlobalContext,
    input_admissions: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    installers: dolores_infra::installers::InstallationManager,
    projection_worker: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    catalog_refresh: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    probe_scope: Arc<dolores_infra::tools::Scope>,
    probe_owner: dolores_infra::tools::ToolRuntimeOwner,
}

impl CoreService {
    pub fn bundled_runtime_info(&self) -> Result<Option<serde_json::Value>> {
        self.ctx.runtimes().info()
    }
    pub async fn conversation_preview(
        &self,
        session: &str,
        cursor: Option<&str>,
    ) -> Result<dolores_infra::storage::conversation::preview::PreviewPage> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session).await?;
        let store = self.ctx.data_home().open_session(session).await?;
        dolores_infra::storage::conversation::preview::page(store.read_pool(), cursor).await
    }
    pub async fn conversation_resource(
        &self,
        session: &str,
        hash: &str,
    ) -> Result<(String, Vec<u8>)> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session).await?;
        let store = self.ctx.data_home().open_session(session).await?;
        dolores_infra::storage::conversation::resources::public_resource(store.read_pool(), hash)
            .await
    }
    pub async fn new(data_home: impl Into<PathBuf>) -> Result<Self> {
        Self::with_installers(data_home, &[]).await
    }

    pub async fn with_installers(
        data_home: impl Into<PathBuf>,
        builtin_installers: &[crate::BuiltinInstaller],
    ) -> Result<Self> {
        Self::with_browser(data_home, builtin_installers, None).await
    }
    pub async fn with_browser(
        data_home: impl Into<PathBuf>,
        builtin_installers: &[crate::BuiltinInstaller],
        browser: Option<Arc<dyn crate::BrowserHost>>,
    ) -> Result<Self> {
        Box::pin(Self::with_runtimes(data_home, builtin_installers, browser, None)).await
    }
    pub async fn with_runtimes(
        data_home: impl Into<PathBuf>,
        builtin_installers: &[crate::BuiltinInstaller],
        browser: Option<Arc<dyn crate::BrowserHost>>,
        runtime_root: Option<PathBuf>,
    ) -> Result<Self> {
        let data_home = data_home.into();
        let data_home = DataHome::open(data_home).await?;
        data_home.prepare_conversations().await?;
        let ctx = GlobalContext::with_browser(data_home, browser).with_runtime_root(runtime_root);
        let (catalog_refresh_requests, requests) = tokio::sync::watch::channel(());
        let installers = dolores_infra::installers::InstallationManager::new(
            dolores_infra::installers::InstallationStore::new(
                ctx.data_home().db_pool().clone(),
                ctx.data_home().root().to_owned(),
                dolores_infra::utils::paths::current_exe_dir()?,
            ),
            catalog_refresh_requests.clone(),
        )
        .await?;
        installers.register_builtins(builtin_installers).await?;
        let (probe_scope, probe_owner) = dolores_infra::tools::Scope::service("mcp-catalog");
        let catalog_refresh =
            tool_catalog::spawn_tool_catalog_refresh(ctx.clone(), probe_scope.clone(), requests);
        let projection_worker = tokio::spawn({
            let home = ctx.data_home().clone();
            async move {
                loop {
                    if let Err(error) = home.reconcile_conversation_projections().await {
                        tracing::debug!("conversation projections pending: {error:#}");
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        });
        Ok(Self {
            projection_worker: std::sync::Mutex::new(Some(projection_worker)),
            ctx,
            input_admissions: Default::default(),
            installers,
            catalog_refresh: std::sync::Mutex::new(Some(catalog_refresh)),
            probe_scope,
            probe_owner,
        })
    }

    async fn input_admission(&self, key: String) -> tokio::sync::OwnedMutexGuard<()> {
        let mutex = self
            .input_admissions
            .lock()
            .unwrap()
            .entry(key)
            .or_default()
            .clone();
        mutex.lock_owned().await
    }

    pub fn installers(&self) -> &dolores_infra::installers::InstallationManager {
        &self.installers
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn startup_refreshes_builtin_catalog_without_creating_an_agent() {
        let temp = tempfile::tempdir().unwrap();
        let service = CoreService::new(temp.path()).await.unwrap();
        let count = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let count: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM global_tool_catalog WHERE source_kind = 'builtin'",
                )
                .fetch_one(service.ctx.data_home().db_pool())
                .await
                .unwrap();
                if count > 0 {
                    break count;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("builtin catalog refresh timed out");

        assert!(
            count >= 20,
            "expected complete builtin catalog, got {count}"
        );
    }
}

impl CoreService {
    pub async fn shutdown(&self) -> Result<()> {
        self.shutdown_until(tokio::time::Instant::now() + std::time::Duration::from_secs(5))
            .await
    }
    pub async fn shutdown_until(&self, deadline: tokio::time::Instant) -> Result<()> {
        let projection = self
            .projection_worker
            .lock()
            .expect("projection task lock")
            .take();
        if let Some(task) = projection {
            task.abort();
            let _ = task.await;
        }
        let task = self
            .catalog_refresh
            .lock()
            .expect("catalog task lock")
            .take();
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
        }
        let manager = self.ctx.agent_manager().clone();
        let (mut errors, probes, installers) = tokio::join!(
            manager.stop_all_until(deadline),
            self.probe_owner.shutdown(deadline),
            self.installers.shutdown_until(deadline),
        );
        if let Err(error) = installers {
            errors.push(format!("installer shutdown: {error:#}"));
        }
        if !probes.complete {
            errors.extend(probes.errors);
        }
        if !errors.is_empty() {
            anyhow::bail!("incomplete runtime shutdown: {}", errors.join("; "))
        }
        Ok(())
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
        dolores_infra::model::tools::validate_additional_params(
            &model_data.default_additional_params,
        )?;
        let mut model_data = model_data;
        model_data.default_additional_params = normalize_additional_params(
            &model_data.additional_params_schema,
            &model_data.default_additional_params,
        );
        let set_default = model_data.is_default;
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
        let res = ConversationData::query(sess_store.read_pool(), req).await?;
        Ok(res)
    }

    pub async fn query_latest_conversation(
        &self,
        session_id: &str,
        limit: usize,
    ) -> Result<QueryConversationResp> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let sess_store = self.ctx.data_home().open_session(sess.id.as_str()).await?;
        Ok(ConversationData::query_latest(sess_store.read_pool(), limit).await?)
    }

    pub async fn query_conversation_before(
        &self,
        session_id: &str,
        before_cursor: &str,
        limit: usize,
    ) -> Result<QueryConversationResp> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let sess_store = self.ctx.data_home().open_session(sess.id.as_str()).await?;
        Ok(ConversationData::query_before(sess_store.read_pool(), before_cursor, limit).await?)
    }

    pub async fn query_conversation_entries(
        &self,
        session_id: &str,
        ids: &[i64],
    ) -> Result<QueryConversationResp> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let store = self.ctx.data_home().open_session(session_id).await?;
        ConversationData::query_entries(store.read_pool(), ids).await
    }
    pub async fn query_conversation_by_ids(
        &self,
        session_id: &str,
        ids: &[i64],
    ) -> Result<Vec<ConversationData>> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let sess_store = self.ctx.data_home().open_session(sess.id.as_str()).await?;
        Ok(ConversationData::query_by_ids(sess_store.read_pool(), ids).await?)
    }

    pub fn get_tool_runtime_state(
        &self,
        session_id: &str,
    ) -> Option<dolores_infra::tools::ScopeRuntimeSnapshot> {
        self.ctx
            .agent_manager()
            .get(session_id)
            .map(|handle| handle.scope().inspect())
    }

    pub async fn search_tool_directory(
        &self,
        session_id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<ToolDirectoryServerMatch>> {
        let session = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let policy = session_resource::load_policy(
            self.ctx.data_home().db_pool(),
            session_id,
            SessionResourceKind::McpServer,
        )
        .await?;
        let allowed = McpServerRegistration::all(self.ctx.data_home().db_pool())
            .await?
            .into_iter()
            .filter(|server| {
                server.enabled
                    && server.allowed_agent_kinds.contains(&session.agent_kind)
                    && policy.allows(&server.id)
            })
            .map(|server| server.id)
            .collect();
        GlobalToolCatalogStore::new(self.ctx.data_home().db_pool().clone())
            .search(query, &allowed, limit)
            .await
    }

    pub async fn list_pending_agent_input(
        &self,
        session_id: &str,
    ) -> Result<Vec<AgentInputRequestData>> {
        let session = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let store = self.ctx.data_home().open_session(&session.id).await?;
        AgentInputRequestData::list_pending(store.conversation_pool(), session_id).await
    }

    pub async fn get_agent_plan(&self, session_id: &str) -> Result<Option<AgentPlanData>> {
        let session = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let store = self.ctx.data_home().open_session(&session.id).await?;
        AgentPlanData::find_optional(store.conversation_pool(), session_id).await
    }

    pub async fn answer_agent_input(
        &self,
        session_id: &str,
        request_id: &str,
        answer: serde_json::Value,
    ) -> Result<()> {
        let session = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let store = self.ctx.data_home().open_session(&session.id).await?;
        let request = AgentInputRequestData::find_optional(store.conversation_pool(), request_id)
            .await?
            .ok_or_else(|| anyhow!("agent input request not found: {request_id}"))?;
        if request.session_id != session_id {
            return Err(anyhow!(
                "agent input request does not belong to session {session_id}"
            ));
        }
        let answer =
            validate_answer(&request.questions, &answer).map_err(|error| anyhow!(error))?;
        let changed = AgentInputRequestData::transition_pending(
            store.conversation_pool(),
            request_id,
            AgentInputRequestStatus::Answered,
            Some(&answer),
        )
        .await?;
        if !changed {
            let current =
                AgentInputRequestData::find_optional(store.conversation_pool(), request_id)
                    .await?
                    .ok_or_else(|| anyhow!("agent input request disappeared: {request_id}"))?;
            if current.status != AgentInputRequestStatus::Answered || current.answer != Some(answer)
            {
                return Err(anyhow!("agent input request is already {}", current.status));
            }
            return Ok(());
        }
        dolores_infra::events::notify::service_notify(
            ServiceNotification::agent_input_request_changed(session_id, request_id),
        );
        Ok(())
    }

    pub async fn cancel_agent_input(&self, session_id: &str, request_id: &str) -> Result<()> {
        let session = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let store = self.ctx.data_home().open_session(&session.id).await?;
        let request = AgentInputRequestData::find_optional(store.conversation_pool(), request_id)
            .await?
            .ok_or_else(|| anyhow!("agent input request not found: {request_id}"))?;
        if request.session_id != session_id {
            return Err(anyhow!(
                "agent input request does not belong to session {session_id}"
            ));
        }
        let changed = AgentInputRequestData::transition_pending(
            store.conversation_pool(),
            request_id,
            AgentInputRequestStatus::Canceled,
            None,
        )
        .await?;
        if !changed {
            let current =
                AgentInputRequestData::find_optional(store.conversation_pool(), request_id)
                    .await?
                    .ok_or_else(|| anyhow!("agent input request disappeared: {request_id}"))?;
            if current.status != AgentInputRequestStatus::Canceled {
                return Err(anyhow!("agent input request is already {}", current.status));
            }
            return Ok(());
        }
        dolores_infra::events::notify::service_notify(
            ServiceNotification::agent_input_request_changed(session_id, request_id),
        );
        Ok(())
    }

    pub async fn get_tool_call_result_at(
        &self,
        session_id: &str,
        seq: i64,
        index: usize,
    ) -> Result<Option<ConversationData>> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let store = self.ctx.data_home().open_session(session_id).await?;
        Ok(
            ConversationData::find_tool_results(store.read_pool(), &[(seq, index)])
                .await?
                .remove(&(seq, index)),
        )
    }
    pub async fn call_executions(
        &self,
        session_id: &str,
        seq: i64,
        index: usize,
    ) -> Result<Vec<dolores_infra::database::model::ToolInvocationData>> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let store = self.ctx.data_home().open_session(session_id).await?;
        let ids = dolores_infra::storage::conversation::reader::call_execution_ids(
            store.read_pool(),
            seq,
            index,
        )
        .await?;
        let mut attempts =
            dolores_infra::database::model::ToolInvocationData::find_many(store.read_pool(), &ids)
                .await?;
        Ok(ids
            .into_iter()
            .filter_map(|id| attempts.remove(&id))
            .collect())
    }
    pub async fn get_tool_call_results(
        &self,
        session_id: &str,
        tool_calls: &[(i64, usize)],
    ) -> Result<HashMap<(i64, usize), ConversationData>> {
        let sess = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let sess_store = self.ctx.data_home().open_session(sess.id.as_str()).await?;
        let results =
            ConversationData::find_tool_results(sess_store.conversation_pool(), tool_calls).await?;
        Ok(results)
    }

    pub async fn get_tool_invocation_result(
        &self,
        session_id: &str,
        request_id: &str,
        tool_call_id: &str,
    ) -> Result<Option<dolores_infra::database::model::ToolInvocationData>> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let session = self.ctx.data_home().open_session(session_id).await?;
        dolores_infra::database::model::ToolInvocationData::find_for_call(
            session.conversation_pool(),
            request_id,
            tool_call_id,
        )
        .await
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
        if let Some(handle) = self.ctx.agent_manager().get(sess.id.as_str()) {
            if handle.alive() {
                handle.stop().await?;
            }
        }

        let descendants = dolores_infra::session::persistence::list_descendants_deepest_first(
            self.ctx.data_home().db_pool(),
            &sess.id,
        )
        .await?;
        for descendant in &descendants {
            if let Some(handle) = self.ctx.agent_manager().get(&descendant.id) {
                if handle.alive() {
                    handle.stop().await?;
                }
            }
        }

        let mut session_ids = descendants
            .iter()
            .map(|descendant| descendant.id.clone())
            .collect::<Vec<_>>();
        session_ids.push(sess.id.clone());
        dolores_infra::session::persistence::delete_sessions_with_resource_rules(
            self.ctx.data_home().db_pool(),
            &session_ids,
        )
        .await?;
        dolores_infra::events::notify::service_notify(ServiceNotification::session_list_changed());

        for deleted_session_id in &session_ids {
            self.ctx
                .data_home()
                .close_session_pool(deleted_session_id)
                .await;
        }
        if let Err(e) = tokio::fs::remove_dir_all(sess.session_dir.as_str()).await {
            dolores_infra::error!("Failed to delete session dir: {session_id}: {e}");
        }
        if delete_workspace && sess.workspace_kind == WorkspaceKind::Managed {
            if let Err(e) = tokio::fs::remove_dir_all(sess.workspace_path.as_str()).await {
                dolores_infra::error!("Failed to delete session workspace: {e}");
            }
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use dolores_infra::database::model::{AgentKind, SessionStatus};
    use dolores_infra::model::ModelCapabilities;

    fn session_data(
        id: &str,
        parent_id: Option<String>,
        session_dir: &std::path::Path,
        conversation_path: &std::path::Path,
        workspace_path: &std::path::Path,
    ) -> SessionData {
        let now = Utc::now();
        SessionData {
            id: id.to_string(),
            name: id.to_string(),
            agent_kind: if parent_id.is_some() {
                AgentKind::Sub
            } else {
                AgentKind::Main
            },
            parent_id,
            current_model_id: None,
            project_id: dolores_infra::database::model::DEFAULT_PROJECT_ID.to_string(),
            workspace_path: workspace_path.to_string_lossy().into_owned(),
            workspace_kind: WorkspaceKind::Managed,
            session_dir: session_dir.to_string_lossy().into_owned(),
            status: SessionStatus::Ready,
            extra_data: Default::default(),
            conversation_path: conversation_path.to_string_lossy().into_owned(),
            latest_usage_json: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn upsert_model_normalizes_additional_params() {
        let temp = tempfile::tempdir().unwrap();
        let service = CoreService::new(temp.path().join("data")).await.unwrap();
        service
            .upsert_provider(ProviderData {
                id: "provider-1".to_string(),
                name: "provider".to_string(),
                icon_data: Vec::new(),
                icon_media_type: String::new(),
                base_url: "https://example.com".to_string(),
                key: "key".to_string(),
                api_protocol: dolores_infra::model::ApiProtocol::default(),
            })
            .await
            .unwrap();
        service
            .upsert_model(ModelData {
                id: "model-1".to_string(),
                provider_id: "provider-1".to_string(),
                name: "model".to_string(),
                api_model: "model".to_string(),
                api_protocol: dolores_infra::model::ApiProtocol::default(),
                capabilities: ModelCapabilities::default(),
                is_default: false,
                max_retries: 3,
                max_context_tokens: None,
                max_completion_tokens: None,
                max_parallel_tool_calls: 1,
                temperature: 0.7,
                additional_params_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "reasoning": {
                            "type": "object",
                            "properties": {
                                "effort": { "type": "string", "enum": ["low", "high"] }
                            }
                        }
                    }
                }),
                default_additional_params: serde_json::json!({
                    "reasoning": { "effort": "high", "unsupported": true },
                    "unknown": true
                }),
            })
            .await
            .unwrap();

        let model = service
            .get_models("provider-1")
            .await
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(
            model.default_additional_params,
            serde_json::json!({ "reasoning": { "effort": "high" } })
        );
    }

    #[tokio::test]
    async fn session_model_settings_normalize_additional_params() {
        let temp = tempfile::tempdir().unwrap();
        let service = CoreService::new(temp.path().join("data")).await.unwrap();
        service
            .upsert_provider(ProviderData {
                id: "provider-1".to_string(),
                name: "provider".to_string(),
                icon_data: Vec::new(),
                icon_media_type: String::new(),
                base_url: "https://example.com".to_string(),
                key: "key".to_string(),
                api_protocol: dolores_infra::model::ApiProtocol::default(),
            })
            .await
            .unwrap();
        service
            .upsert_model(ModelData {
                id: "model-1".to_string(),
                provider_id: "provider-1".to_string(),
                name: "model".to_string(),
                api_model: "model".to_string(),
                api_protocol: dolores_infra::model::ApiProtocol::default(),
                capabilities: ModelCapabilities::default(),
                is_default: false,
                max_retries: 3,
                max_context_tokens: None,
                max_completion_tokens: None,
                max_parallel_tool_calls: 1,
                temperature: 0.7,
                additional_params_schema: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "reasoning": {
                            "type": "object",
                            "properties": {
                                "effort": { "type": "string", "enum": ["low", "high"] }
                            }
                        }
                    }
                }),
                default_additional_params: serde_json::json!({}),
            })
            .await
            .unwrap();
        let workspace = service.ctx.data_home().create_workspace().await.unwrap();
        let session_store = service.ctx.data_home().create_session().await.unwrap();
        let session = session_data(
            session_store.session_id(),
            None,
            session_store.root(),
            session_store.conversation_db(),
            &workspace,
        );
        dolores_infra::session::persistence::insert_with_default_resource_rules(
            service.ctx.data_home().db_pool(),
            &session,
        )
        .await
        .unwrap();

        let saved = service
            .update_session_model_settings(
                &session.id,
                "model-1",
                serde_json::json!({
                    "reasoning": { "effort": "high", "unsupported": true },
                    "unknown": true
                }),
                1,
            )
            .await
            .unwrap();

        assert_eq!(
            saved.extra_data.model_additional_params,
            serde_json::json!({ "reasoning": { "effort": "high" } })
        );
    }

    #[tokio::test]
    async fn creating_project_notifies_lists_after_persistence() {
        let temp = tempfile::tempdir().unwrap();
        let service = CoreService::new(temp.path().join("data")).await.unwrap();
        let mut notifications = service.subscribe();
        let project = service
            .create_project("Project".into(), temp.path().to_path_buf())
            .await
            .unwrap();
        assert!(
            service
                .get_projects()
                .await
                .unwrap()
                .iter()
                .any(|row| row.id == project.id)
        );
        let mut notified = false;
        while let Ok(notification) = notifications.try_recv() {
            if let ServiceNotification::DataChanged(
                dolores_infra::events::event::DataChangedEvent::Session { id },
            ) = notification
            {
                notified |= id.is_empty();
            }
        }
        assert!(notified, "project creation must invalidate home lists");
    }

    #[tokio::test]
    async fn updating_session_notifies_after_persistence() {
        let temp = tempfile::tempdir().unwrap();
        let service = CoreService::new(temp.path().join("data")).await.unwrap();
        let workspace = service.ctx.data_home().create_workspace().await.unwrap();
        let store = service.ctx.data_home().create_session().await.unwrap();
        let mut session = session_data(
            store.session_id(),
            None,
            store.root(),
            store.conversation_db(),
            &workspace,
        );
        session.current_model_id = Some("previous-model".into());
        dolores_infra::session::persistence::insert_with_default_resource_rules(
            service.ctx.data_home().db_pool(),
            &session,
        )
        .await
        .unwrap();
        let mut notifications = service.subscribe();

        service
            .update_session(dolores_infra::domain::request::UpdateSessionReq {
                session_id: session.id.clone(),
                name: "Renamed".into(),
                current_model_id: None,
            })
            .await
            .unwrap();

        let saved = SessionData::find_by_id(service.ctx.data_home().db_pool(), &session.id)
            .await
            .unwrap();
        assert_eq!(saved.name, "Renamed");
        let mut notified = false;
        while let Ok(notification) = notifications.try_recv() {
            if let ServiceNotification::DataChanged(
                dolores_infra::events::event::DataChangedEvent::Session { id },
            ) = notification
            {
                notified |= id == session.id;
            }
        }
        assert!(notified, "renaming must emit the updated session id");
    }

    #[tokio::test]
    async fn deleting_parent_removes_descendant_records_and_session_tree() {
        let temp = tempfile::tempdir().unwrap();
        let service = CoreService::new(temp.path().join("data")).await.unwrap();
        let workspace = service.ctx.data_home().create_workspace().await.unwrap();
        let parent_store = service.ctx.data_home().create_session().await.unwrap();
        let child_store = parent_store.create_subsession().await.unwrap();
        let parent = session_data(
            parent_store.session_id(),
            None,
            parent_store.root(),
            parent_store.conversation_db(),
            &workspace,
        );
        let child = session_data(
            child_store.session_id(),
            Some(parent.id.clone()),
            child_store.root(),
            child_store.conversation_db(),
            &workspace,
        );
        dolores_infra::session::persistence::insert_with_default_resource_rules(
            service.ctx.data_home().db_pool(),
            &parent,
        )
        .await
        .unwrap();
        dolores_infra::session::persistence::insert_with_default_resource_rules(
            service.ctx.data_home().db_pool(),
            &child,
        )
        .await
        .unwrap();
        let parent_dir = parent_store.root().to_path_buf();
        child_store.conversation_pool().close().await;
        drop(child_store);
        drop(parent_store);
        let mut notifications = service.subscribe();

        service
            .delete_session_with_options(&parent.id, false)
            .await
            .unwrap();

        assert!(
            SessionData::find_by_id(service.ctx.data_home().db_pool(), &parent.id)
                .await
                .is_err()
        );
        assert!(
            SessionData::find_by_id(service.ctx.data_home().db_pool(), &child.id)
                .await
                .is_err()
        );
        assert!(!parent_dir.exists());
        assert!(workspace.exists());
        let mut notified = false;
        while let Ok(notification) = notifications.try_recv() {
            if let ServiceNotification::DataChanged(
                dolores_infra::events::event::DataChangedEvent::Session { id },
            ) = notification
            {
                notified |= id.is_empty();
            }
        }
        assert!(notified, "deleting sessions must invalidate home lists");
    }
}

impl Drop for CoreService {
    fn drop(&mut self) {
        if let Some(task) = self
            .projection_worker
            .get_mut()
            .expect("projection task lock")
            .take()
        {
            task.abort();
        }
        if let Some(task) = self
            .catalog_refresh
            .get_mut()
            .expect("catalog task lock")
            .take()
        {
            task.abort();
        }
    }
}

mod agents;
