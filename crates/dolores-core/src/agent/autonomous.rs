use std::path::PathBuf;
use super::execution::{ExecutionAgent, ExecutionAgentServices};
use crate::agent::recovery::{recovery_user_input_summary, AgentRecovery, RecoveryConfig, RecoveryRequest};
use crate::agent::recovery_memory::RecoveryMemory;
use crate::agent::{AgentInputPreparer, AgentRunResult, ConversationStore};
use crate::model::{ModelProfile, RigCompletionModel};
use crate::storage::{DataHome, SessionStore};
use crate::Result;
use rig_core::message::UserContent;
use rig_core::OneOrMany;
use std::sync::{atomic::AtomicBool, Arc};
use crate::agent::factory::ToolRegistryBuilder;
use crate::config::{AgentConfig, ConfigTemplateContext};
use crate::context::AgentContext;
use crate::tools::configured::load_configured_tools;
use crate::tools::pfs::PfsToolRuntime;

pub(crate) struct AutonomousAgent {
    id: String,
    agent: ExecutionAgent,
    session_store: SessionStore,
    input_preparer: AgentInputPreparer,
    recovery: AgentRecovery,
    recovery_memory: RecoveryMemory,
}

#[derive(Clone)]
pub(crate) struct AgentRuntimeConfig {
    pub(crate) model: RigCompletionModel,
    pub(crate) model_profile: Option<ModelProfile>,
    pub(crate) parallel_tool_calls: bool,
    pub(crate) max_parallel_tool_calls: usize,
    pub(crate) tool_registry_builder: ToolRegistryBuilder,
    pub(crate) session_store: SessionStore,
    pub(crate) conversation_store: ConversationStore,
    pub(crate) workspace_root: PathBuf,
}

impl AutonomousAgent {
    pub(crate) async fn create(
        workspace_dir: PathBuf,
        profile: AgentConfig,
        data_home: DataHome,
        config_template_context: ConfigTemplateContext,
    ) -> Self {
        let session_store = data_home.create_session().await?;
        let private_dir = session_store.private_dir();
        let input_preparer = AgentInputPreparer::new(session_store.private_dir().clone(), session_store.root());
        let recovery = AgentRecovery::new(RecoveryConfig {
            base_config: cfg,
            system_prompt: crate::agent::recovery::RECOVERY_SYSTEM_PROMPT.to_string(),
            identity: "ChatAgent".to_string(),
            rules: crate::config::builtin_agent_rules(),
        });
        let context = AgentContext::new(profile.system_prompt, profile.identity, profile.rules, workspace_dir);
        // create tool registry
        let tool_registry = load_configured_tools(config_template_context, ).await?;

        let resolved_model =
            resolve_startup_model(&data_home, &session_id, &app_config.agent.model).await?;
        let (model, model_profile) = create_model(&resolved_model).await?;

        let pfs_runtime = PfsToolRuntime::create(workspace_dir.clone(), process_dir.clone()).await?;
        let tool_specs = load_configured_tool_specs(base_template.clone(), &app_config.tools).await?;
        let tool_registry_builder = ToolRegistryBuilder::new(
            base_template.clone(),
            data_home.pool(),
            pfs_runtime.clone(),
            agent_manager.clone(),
            tool_specs,
            app_config.tools.command_timeout_max_ms,
            app_config.mcp.clone(),
        );


        let agent = ExecutionAgent::new(
            context,
            self.config.model.clone(),
            ExecutionAgentServices {
                tool_registry: Some(tool_registry),
                private_dir: self.config.session_store.private_dir().clone(),
                conversation_store: self.config.conversation_store.clone(),
                workspace_root: self.config.workspace_root.clone(),
                model_profile: self.config.model_profile.clone(),
                parallel_tool_calls: self.config.parallel_tool_calls,
                max_parallel_tool_calls: self.config.max_parallel_tool_calls,
            },
        );
        Self {
            id: id.into(),
            agent,
            session_store: services.session_store,
            input_preparer: services.input_preparer,
            log_ref: services.log_ref,
            recovery: services.recovery,
            recovery_memory: RecoveryMemory::default(),
        }
    }


    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn log_ref(&self) -> AgentLogRef {
        self.log_ref.clone()
    }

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
        stop_requested: Option<Arc<AtomicBool>>,
        run_once: bool,
    ) -> Result<AgentRunResult> {
        let run_id = uuid::Uuid::new_v4().simple().to_string();
        let user_input = self.input_preparer.prepare(user_input, &run_id).await?;
        self.recovery_memory
            .record_user_input(recovery_user_input_summary(&user_input));
        let mut pending = user_input;
        loop {
            let run_result = self
                .agent
                .run_with_stop(pending, max_turns, stop_requested.clone(), &run_id)
                .await;
            match run_result {
                Ok(result) => {
                    self.recovery_memory
                        .record_final_answer(&result.final_answer);
                    return Ok(result);
                }
                Err(exc) => {
                    if run_once || !exc.is_rebootable() {
                        return Err(exc);
                    }
                    self.recovery_memory
                        .record_assistant_history(self.agent.clone_context().await.history());
                    let recovered_input = self
                        .recovery
                        .recover_input(RecoveryRequest {
                            recent_user_inputs: &self.recovery_memory.user_inputs(),
                            final_answer: self.recovery_memory.final_answer(),
                            assistant_signals: &self.recovery_memory.assistant_progress(),
                            stop_requested: stop_requested.clone(),
                        })
                        .await;
                    let recovery_content = OneOrMany::one(UserContent::text(recovered_input));
                    self.agent.reset_context_history().await;
                    pending = recovery_content;
                }
            }
        }
    }
}
