use super::execution::{ExecutionAgent, ExecutionAgentServices, ExecutionRunOut};
use crate::Result;
use crate::agent::cache::StreamCache;
use crate::agent::error::AgentRunError;
use crate::agent::recovery::{AgentRecovery, RecoveryRequest};
use crate::agent::{AgentInputPreparer, AgentRunResult};
use crate::context::AgentContext;
use crate::database::model::ConversationData;
use crate::model::{ModelProfile, RigCompletionModel};
use crate::service::event::ContextRecoveryEvent;
use crate::service::notify::ServiceNotification;
use crate::storage::SessionStore;
use crate::tools::ToolRegistry;
use rig_core::OneOrMany;
use rig_core::message::{Message, UserContent};
use sqlx::SqlitePool;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct AutonomousAgent {
    inner: Arc<Inner>,
    agent: Arc<Mutex<ExecutionAgent>>,
}

struct Inner {
    id: String,
    session_store: SessionStore,
    next_model: parking_lot::Mutex<Option<(RigCompletionModel, ModelProfile)>>,
    stream_cache: Arc<StreamCache>,
    input_preparer: AgentInputPreparer,
    recovery: Option<AgentRecovery>,
}

impl AutonomousAgent {
    pub async fn create(
        system_prompt: String,
        identity: String,
        rules: Vec<String>,
        workspace_dir: PathBuf,
        tool_registry: ToolRegistry,
        session_store: SessionStore,
        model: RigCompletionModel,
        model_profile: ModelProfile,
        recovery: Option<AgentRecovery>,
        data_home_pool: SqlitePool,
    ) -> anyhow::Result<Self> {
        let input_preparer =
            AgentInputPreparer::new(session_store.private_dir().clone(), session_store.root());
        let history = ConversationData::get_epoch(session_store.conversation_pool(), None)
            .await
            .unwrap_or_else(|_| Vec::new());
        let (history, epoch) = unpack_context_history(history);
        let context = AgentContext::new(
            system_prompt,
            identity,
            rules,
            workspace_dir.clone(),
            history,
        );
        let context = Arc::new(parking_lot::Mutex::new(context));
        let agent = ExecutionAgent::new(
            session_store.session_id().to_string(),
            context.clone(),
            model,
            ExecutionAgentServices {
                tool_registry: Some(tool_registry),
                private_dir: session_store.private_dir().clone(),
                conversation_store: session_store.get_conversation_store(),
                workspace_root: workspace_dir,
                model_profile,
                epoch,
                data_home_pool,
            },
        );
        Ok(Self {
            inner: Arc::new(Inner {
                id: agent.id().to_string(),
                session_store,
                next_model: Default::default(),
                stream_cache: agent.clone_stream_cache(),
                input_preparer,
                recovery,
            }),
            agent: Arc::new(Mutex::new(agent)),
        })
    }

    #[inline(always)]
    pub fn id(&self) -> &str {
        self.inner.id.as_str()
    }

    #[inline(always)]
    pub fn clone_stream_cache(&self) -> Arc<StreamCache> {
        self.inner.stream_cache.clone()
    }

    #[allow(unused)]
    pub fn set_model(&self, model: RigCompletionModel, profile: ModelProfile) {
        *self.inner.next_model.lock() = Some((model, profile));
    }

    pub async fn reload_context(&self) -> anyhow::Result<()> {
        let history =
            ConversationData::get_epoch(self.inner.session_store.conversation_pool(), None)
                .await
                .unwrap_or_else(|_| Vec::new());
        let (history, epoch) = unpack_context_history(history);
        self.agent
            .lock()
            .await
            .reload_context_history(history, epoch);
        Ok(())
    }

    pub async fn run_with_stop(
        &self,
        user_input: Vec<UserContent>,
        max_turns: usize,
        stop_requested: Option<CancellationToken>,
        run_once: bool,
        run_id: String,
    ) -> Result<AgentRunResult, AgentRunError> {
        let user_input = self
            .inner
            .input_preparer
            .prepare(user_input, &run_id)
            .await
            .map_err(|e| AgentRunError::PrepareError(e.to_string()))?;
        let mut pending = user_input;
        let next_model = { self.inner.next_model.lock().take() };
        if let Some((model, profile)) = next_model {
            self.agent.lock().await.set_model(model, profile);
        }
        loop {
            let run_result = self
                .agent
                .lock()
                .await
                .run_with_stop(pending, max_turns, stop_requested.clone(), &run_id)
                .await;
            match run_result {
                Ok(ExecutionRunOut::RunFinished(result)) => {
                    return Ok(result);
                }
                Ok(ExecutionRunOut::ContextResetRequested { summary }) => {
                    let recovery_content = OneOrMany::one(UserContent::text(summary));
                    self.agent.lock().await.start_new_epoch().await;
                    pending = recovery_content.into_iter().collect();
                }
                Err(exc) => match self.inner.recovery.as_ref() {
                    None => {
                        return Err(exc);
                    }
                    Some(recovery) => {
                        if run_once || !exc.is_rebootable() {
                            return Err(exc);
                        }
                        crate::service::notify::service_notify(
                            ServiceNotification::agent_context_recovery(
                                ContextRecoveryEvent::Start {
                                    session_id: self.id().to_string(),
                                },
                            ),
                        );
                        let recovered_input = recovery
                            .recover_input(RecoveryRequest {
                                agent_id: self.id(),
                                stop_requested: stop_requested.clone(),
                            })
                            .await;
                        let recovery_content = OneOrMany::one(UserContent::text(recovered_input));
                        self.agent.lock().await.start_new_epoch().await;
                        pending = recovery_content.into_iter().collect();
                        crate::service::notify::service_notify(
                            ServiceNotification::agent_context_recovery(
                                ContextRecoveryEvent::End {
                                    session_id: self.id().to_string(),
                                },
                            ),
                        );
                    }
                },
            }
        }
    }
}
fn unpack_context_history(history: Vec<ConversationData>) -> (Vec<Message>, i64) {
    let epoch = history.first().map_or(0, |message| message.epoch);
    let history = history.into_iter().map(|message| message.message).collect();
    (history, epoch)
}
