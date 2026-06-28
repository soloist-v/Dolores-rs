use super::execution::ExecutionAgent;
use crate::agent::recovery::{recovery_user_input_summary, AgentRecovery, RecoveryRequest};
use crate::agent::recovery_memory::RecoveryMemory;
use crate::agent::{AgentInputPreparer, AgentLogRef, AgentLogger, AgentRunResult};
use crate::model::{ModelProfile, RigCompletionModel};
use crate::storage::SessionStore;
use crate::Result;
use rig_core::message::UserContent;
use rig_core::OneOrMany;
use std::sync::{atomic::AtomicBool, Arc};

pub(crate) struct AutonomousAgent {
    id: String,
    agent: ExecutionAgent,
    session_store: SessionStore,
    input_preparer: AgentInputPreparer,
    agent_logger: AgentLogger,
    recovery: AgentRecovery,
    recovery_memory: RecoveryMemory,
}

#[derive(Clone)]
pub(crate) struct AutonomousAgentServices {
    pub(crate) session_store: SessionStore,
    pub(crate) input_preparer: AgentInputPreparer,
    pub(crate) agent_logger: AgentLogger,
    pub(crate) recovery: AgentRecovery,
}

impl AutonomousAgent {
    pub(crate) fn new(
        id: impl Into<String>,
        agent: ExecutionAgent,
        services: AutonomousAgentServices,
    ) -> Self {
        Self {
            id: id.into(),
            agent,
            session_store: services.session_store,
            input_preparer: services.input_preparer,
            agent_logger: services.agent_logger,
            recovery: services.recovery,
            recovery_memory: RecoveryMemory::default(),
        }
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn log_ref(&self) -> AgentLogRef {
        self.agent_logger.log_ref()
    }

    pub(crate) async fn set_model(
        &mut self,
        model: RigCompletionModel,
        model_profile: ModelProfile,
    ) {
        self.agent.set_model(model, model_profile).await;
    }

    pub(crate) async fn reload_context_from_store(&mut self) -> Result<()> {
        let context = if let Some(restored) = self.session_store.load_context().await? {
            restored
        } else {
            self.agent.clone_context().await
        };
        self.agent.set_context(context).await;
        Ok(())
    }

    pub(crate) async fn run(
        &mut self,
        user_input: OneOrMany<UserContent>,
        max_turns: usize,
    ) -> Result<AgentRunResult> {
        self.run_with_stop(user_input, max_turns, None, false).await
    }

    pub(crate) async fn run_with_stop(
        &mut self,
        user_input: OneOrMany<UserContent>,
        max_turns: usize,
        stop_requested: Option<Arc<AtomicBool>>,
        run_once: bool,
    ) -> Result<AgentRunResult> {
        let run_id = uuid::Uuid::new_v4().simple().to_string();
        let user_input = self.input_preparer.prepare(user_input, &run_id).await?;
        self.agent_logger.start_run(&run_id, &user_input).await?;
        self.recovery_memory
            .record_user_input(recovery_user_input_summary(&user_input));
        let mut pending = user_input;
        loop {
            let run_result = self
                .agent
                .run_with_stop(pending, max_turns, stop_requested.clone())
                .await;
            if let Err(exc) = self.save_current_context_snapshot().await {
                eprintln!("failed to save Agent context snapshot: {exc:#}");
                return Err(exc);
            }
            match run_result {
                Ok(result) => {
                    self.recovery_memory
                        .record_final_answer(&result.final_answer);
                    let final_result = Ok(result);
                    self.agent_logger
                        .finish_run(Some(&run_id), &final_result)
                        .await;
                    return final_result;
                }
                Err(exc) => {
                    if run_once || !exc.is_rebootable() {
                        let final_result = Err(exc);
                        self.agent_logger
                            .finish_run(Some(&run_id), &final_result)
                            .await;
                        return final_result;
                    }
                    let reason = exc.to_string();
                    self.emit_context_rebuild_start(&reason).await;
                    let conversation_log = self.session_store.conversation_path().await;
                    self.recovery_memory
                        .record_assistant_history(self.agent.clone_context().await.history());
                    let recovered_input = self
                        .recovery
                        .recover_input(RecoveryRequest {
                            conversation_log: &conversation_log,
                            recent_user_inputs: &self.recovery_memory.user_inputs(),
                            final_answer: self.recovery_memory.final_answer(),
                            assistant_signals: &self.recovery_memory.assistant_progress(),
                            stop_requested: stop_requested.clone(),
                        })
                        .await;
                    let recovery_content =
                        OneOrMany::one(UserContent::text(recovered_input.clone()));
                    self.agent_logger.run_event(
                        "synthetic_user_message",
                        serde_json::json!({
                            "text": recovered_input,
                            "input": recovery_content,
                            "synthetic": true,
                            "source": "recovery",
                            "recovery": true,
                        }),
                    );
                    self.agent.reset_context_history().await;
                    if let Err(exc) = self.save_current_context_snapshot().await {
                        eprintln!("failed to save reset Agent context snapshot: {exc:#}");
                        return Err(exc);
                    }
                    pending = recovery_content;
                }
            }
        }
    }

    async fn emit_context_rebuild_start(&self, reason: &str) {
        self.agent_logger.context_rebuild_start(0, 0, reason);
    }

    async fn save_current_context_snapshot(&self) -> Result<()> {
        self.session_store
            .save_context(&self.agent.clone_context().await)
            .await?;
        Ok(())
    }
}
