use super::execution::{ExecutionAgent, ExecutionAgentServices};
use crate::agent::recovery::{AgentRecovery, RecoveryConfig};
use crate::agent::{
    AgentInputPreparer, AgentLogRef, AgentManager, AutonomousAgent, AutonomousAgentServices,
    ConversationStore,
};
use crate::config::{ConfigTemplateContext, McpConfig};
use crate::context::AgentContext;
use crate::model::{ModelProfile, RigCompletionModel};
use crate::storage::SessionStore;
use crate::tools::{
    configured::load_configured_tools, configured::LoadedToolSpecCfg, pfs::PfsToolRuntime,
    ToolRegistry,
};
use crate::utils::AsPosixPath;
use crate::{Error, Result};
use std::path::PathBuf;

#[derive(Clone)]
pub(crate) struct ToolRegistryBuilder {
    config_context: ConfigTemplateContext,
    global_pool: sqlx::SqlitePool,
    pfs_runtime: PfsToolRuntime,
    agent_manager: AgentManager,
    tool_specs: Vec<LoadedToolSpecCfg>,
    command_timeout_max_ms: u64,
    mcp_config: McpConfig,
}

impl ToolRegistryBuilder {
    pub(crate) fn new(
        config_context: ConfigTemplateContext,
        global_pool: sqlx::SqlitePool,
        pfs_runtime: PfsToolRuntime,
        agent_manager: AgentManager,
        tool_specs: Vec<LoadedToolSpecCfg>,
        command_timeout_max_ms: u64,
        mcp_config: McpConfig,
    ) -> Self {
        Self {
            config_context,
            global_pool,
            pfs_runtime,
            agent_manager,
            tool_specs,
            command_timeout_max_ms,
            mcp_config,
        }
    }

    pub(crate) fn without_tool(mut self, name: &str) -> Self {
        self.tool_specs.retain(|spec| spec.name().trim() != name);
        self
    }

    pub(crate) async fn to_tool_registry(
        &self,
        agent_config: &AgentRuntimeConfig,
    ) -> Result<ToolRegistry> {
        let registry = load_configured_tools(
            self.config_context.clone(),
            self.global_pool.clone(),
            self.pfs_runtime.clone(),
            &self.tool_specs,
            self.command_timeout_max_ms,
            &self.mcp_config,
            agent_config,
            self.agent_manager.clone(),
        )
        .await?;
        Ok(registry)
    }
}

pub(crate) struct AgentFactory {
    config: AgentRuntimeConfig,
}

impl AgentFactory {
    pub(crate) async fn create(config: AgentRuntimeConfig) -> Result<Self> {
        if config.agent_id.trim().is_empty() {
            return Err(Error::msg("agent id must not be empty"));
        }
        Ok(Self { config })
    }

    pub(crate) fn config(&self) -> &AgentRuntimeConfig {
        &self.config
    }

    pub(crate) fn set_model(&mut self, model: RigCompletionModel, model_profile: ModelProfile) {
        self.config.model = model;
        self.config.model_profile = Some(model_profile);
    }

    pub(crate) fn create_context(
        &self,
        system_prompt: &str,
        identity: &str,
        rules: Vec<String>,
    ) -> AgentContext {
        let workspace = self.config.workspace_root.as_posix_path();
        let context = AgentContext::new_with_workspace(system_prompt, identity, rules, workspace);
        context
    }

    pub(crate) async fn create_autonomous_agent(
        &self,
        context: AgentContext,
    ) -> Result<AutonomousAgent> {
        let agent = self.create_execution_agent(context).await?;
        let session_dir = self
            .config
            .session_db_path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("session database path must have a parent directory"))?
            .to_path_buf();
        let mut cfg = self.config.clone();
        cfg.tool_registry_builder
            .tool_specs
            .retain(|a| super::recovery::RECOVERY_AGENT_TOOLS.contains(&a.name()));
        let recovery = AgentRecovery::new(RecoveryConfig {
            base_config: cfg,
            system_prompt: crate::agent::recovery::RECOVERY_SYSTEM_PROMPT.to_string(),
            identity: "ChatAgent".to_string(),
            rules: crate::config::builtin_agent_rules(),
        });
        let log_ref = AgentLogRef {
            id: self.config.agent_id.clone(),
            session_db_path: self.config.session_db_path.clone(),
            conversation_path: self.config.conversation_path.clone(),
        };
        Ok(AutonomousAgent::new(
            self.config.agent_id.clone(),
            agent,
            AutonomousAgentServices {
                session_store: self.config.session_store.clone(),
                input_preparer: AgentInputPreparer::new(
                    self.config.private_dir.root.clone(),
                    session_dir,
                ),
                log_ref,
                recovery,
            },
        ))
    }

    async fn create_execution_agent(&self, context: AgentContext) -> Result<ExecutionAgent> {
        let tool_registry = self
            .config
            .tool_registry_builder
            .to_tool_registry(&self.config)
            .await?;
        Ok(ExecutionAgent::new(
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
        ))
    }
}
