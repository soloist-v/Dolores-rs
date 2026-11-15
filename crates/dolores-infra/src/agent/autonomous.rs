//! Dolores host binding: session bootstrap, attachment preparation, and ownership.
//! Run control, context mutation, steering and finalization belong to dolores-core.
use super::execution::{ExecutionAgent, ExecutionAgentServices};
use crate::{
    agent::recovery::AgentRecovery,
    model::{ModelProfile, RigCompletionModel},
    storage::SessionStore,
    tools::{Scope, ToolRuntimeOwner},
};
use sqlx::SqlitePool;
use std::{path::PathBuf, sync::Arc};

#[derive(Clone)]
pub struct AutonomousAgent {
    agent: Arc<ExecutionAgent>,
    session: SessionStore,
    runtime: dolores_core::agent::AgentHandle,
}
impl AutonomousAgent {
    pub(crate) async fn prepare(
        system_prompt: String,
        identity: String,
        rules: Vec<String>,
        workspace_dir: PathBuf,
        scope: Arc<Scope>,
        owner: Option<ToolRuntimeOwner>,
        session_store: SessionStore,
        model: RigCompletionModel,
        model_profile: ModelProfile,
        recovery: Option<AgentRecovery>,
        data_home_pool: SqlitePool,
        kernel: dolores_core::agent::AgentRuntime,
    ) -> anyhow::Result<PreparedAgent> {
        let initial_history =
            crate::storage::conversation::facts::restored(session_store.read_pool())
                .await?
                .messages;
        let instructions =
            crate::context::render_system(&system_prompt, &identity, &rules, &workspace_dir);
        let agent = Arc::new(ExecutionAgent::new(
            session_store.session_id().to_string(),
            instructions,
            model,
            ExecutionAgentServices {
                runtime: kernel,
                scope,
                owner,
                private_dir: session_store.private_dir().clone(),
                session: session_store.clone(),
                workspace_root: workspace_dir,
                model_profile,
                usage_projection: Some(data_home_pool),
                initial_history,
            },
        ));
        agent.set_recovery(recovery);
        Ok(PreparedAgent {
            agent,
            session: session_store,
        })
    }
    pub async fn create(
        system_prompt: String,
        identity: String,
        rules: Vec<String>,
        workspace_dir: PathBuf,
        scope: Arc<Scope>,
        owner: Option<ToolRuntimeOwner>,
        session_store: SessionStore,
        model: RigCompletionModel,
        model_profile: ModelProfile,
        recovery: Option<AgentRecovery>,
        data_home_pool: SqlitePool,
        kernel: dolores_core::agent::AgentRuntime,
    ) -> anyhow::Result<Self> {
        Self::prepare(
            system_prompt,
            identity,
            rules,
            workspace_dir,
            scope,
            owner,
            session_store,
            model,
            model_profile,
            recovery,
            data_home_pool,
            kernel,
        )
        .await?
        .open()
        .await
    }
    pub fn id(&self) -> &str {
        self.agent.id()
    }
    pub fn scope(&self) -> &Arc<Scope> {
        self.agent.scope()
    }
    pub fn runtime(&self) -> &dolores_core::agent::AgentHandle {
        &self.runtime
    }
    pub fn set_model(&self, model: RigCompletionModel, profile: ModelProfile) {
        self.agent.set_model(model, profile);
    }
    pub async fn reload_context(&self) -> anyhow::Result<()> {
        let restored =
            crate::storage::conversation::facts::restored(self.session.read_pool()).await?;
        self.runtime.replace_context(restored.messages).await?;
        Ok(())
    }
}

pub(crate) struct PreparedAgent {
    agent: Arc<ExecutionAgent>,
    session: SessionStore,
}
impl PreparedAgent {
    pub(crate) fn bindings(&self) -> dolores_core::agent::RootBindings {
        self.agent.take_bindings()
    }
    pub(crate) fn opened(
        self,
        runtime: dolores_core::agent::AgentHandle,
    ) -> anyhow::Result<AutonomousAgent> {
        self.agent.bind_opened(runtime.clone())?;
        Ok(AutonomousAgent {
            agent: self.agent,
            session: self.session,
            runtime,
        })
    }
    async fn open(self) -> anyhow::Result<AutonomousAgent> {
        let agent = self.agent;
        let session_store = self.session;
        let runtime = agent.runtime().await?;
        let mut saved = crate::storage::conversation::facts::restored(session_store.read_pool())
            .await?
            .messages;
        let desired = agent.initial_context.first().cloned();
        if let Some(mut desired) = desired {
            let changed = saved.first().is_none_or(|previous| {
                serde_json::to_value(&previous.message).ok()
                    != serde_json::to_value(&desired.message).ok()
            });
            if changed {
                desired.synthetic_by = Some("definition_change".into());
                if saved
                    .first()
                    .is_some_and(|m| matches!(m.message, rig_core::message::Message::System { .. }))
                {
                    saved.remove(0);
                }
                saved.insert(0, desired);
                runtime.replace_context(saved).await?;
            }
        }
        Ok(AutonomousAgent {
            agent,
            session: session_store,
            runtime,
        })
    }
}
