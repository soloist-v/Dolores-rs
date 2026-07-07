use super::execution::{ExecutionAgent, ExecutionAgentServices};
use crate::Result;
use crate::agent::cache::StreamCache;
use crate::agent::recovery::{AgentRecovery, RecoveryRequest};
use crate::agent::{AgentInputPreparer, AgentRunResult};
use crate::context::AgentContext;
use crate::database::model::ConversationData;
use crate::model::{ModelProfile, RigCompletionModel};
use crate::storage::SessionStore;
use crate::tools::ToolRegistry;
use rig_core::OneOrMany;
use rig_core::message::UserContent;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(crate) struct AutonomousAgent {
    agent: ExecutionAgent,
    input_preparer: AgentInputPreparer,
    recovery: Option<AgentRecovery>,
}

impl AutonomousAgent {
    pub(crate) async fn create(
        system_prompt: String,
        identity: String,
        rules: Vec<String>,
        workspace_dir: PathBuf,
        tool_registry: ToolRegistry,
        session_store: SessionStore,
        model: RigCompletionModel,
        model_profile: ModelProfile,
        recovery: Option<AgentRecovery>,
    ) -> anyhow::Result<Self> {
        let input_preparer =
            AgentInputPreparer::new(session_store.private_dir().clone(), session_store.root());
        let history = ConversationData::get_epoch(session_store.conversation_pool(), None)
            .await
            .unwrap_or_else(|_| Vec::new());
        let history = history.into_iter().map(|a| a.message).collect::<Vec<_>>();
        let context = AgentContext::new(
            system_prompt,
            identity,
            rules,
            workspace_dir.clone(),
            history,
        );
        let agent = ExecutionAgent::new(
            session_store.session_id().to_string(),
            context,
            model,
            ExecutionAgentServices {
                tool_registry: Some(tool_registry),
                private_dir: session_store.private_dir().clone(),
                conversation_store: session_store.get_conversation_store(),
                workspace_root: workspace_dir,
                model_profile,
            },
        );
        Ok(Self {
            agent,
            input_preparer,
            recovery,
        })
    }

    #[inline(always)]
    pub(crate) fn id(&self) -> &str {
        self.agent.id()
    }

    #[inline(always)]
    pub(crate) fn stream_cache_cloned(&self) -> Arc<StreamCache> {
        self.agent.stream_cache_cloned()
    }

    #[allow(unused)]
    pub(crate) async fn set_model(
        &mut self,
        model: RigCompletionModel,
        model_profile: ModelProfile,
    ) {
        self.agent.set_model(model, model_profile).await;
    }

    pub(crate) async fn run_with_stop(
        &mut self,
        user_input: OneOrMany<UserContent>,
        max_turns: usize,
        stop_requested: Option<CancellationToken>,
        run_once: bool,
    ) -> Result<AgentRunResult> {
        let run_id = uuid::Uuid::new_v4().simple().to_string();
        let user_input = self.input_preparer.prepare(user_input, &run_id).await?;
        let mut pending = user_input;
        loop {
            let run_result = self
                .agent
                .run_with_stop(pending, max_turns, stop_requested.clone(), &run_id)
                .await;
            match run_result {
                Ok(result) => {
                    return Ok(result);
                }
                Err(exc) => match self.recovery.as_ref() {
                    None => {
                        return Err(exc);
                    }
                    Some(recovery) => {
                        if run_once || !exc.is_rebootable() {
                            return Err(exc);
                        }
                        let recovered_input = recovery
                            .recover_input(RecoveryRequest {
                                agent_id: self.id(),
                                stop_requested: stop_requested.clone(),
                            })
                            .await;
                        let recovery_content = OneOrMany::one(UserContent::text(recovered_input));
                        self.agent.reset_context_history().await;
                        pending = recovery_content;
                    }
                },
            }
        }
    }
}
