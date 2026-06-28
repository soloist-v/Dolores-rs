use super::execution::{ExecutionAgent, ExecutionAgentServices};
use crate::agent::recovery::{AgentRecovery, RecoveryConfig};
use crate::agent::{
    AgentInputPreparer, AgentLogger, AgentManager, AutonomousAgent, AutonomousAgentServices,
};
use crate::config::{ConfigTemplateContext, McpConfig};
use crate::context::AgentContext;
use crate::model::{ModelProfile, RigCompletionModel};
use crate::storage::{PrivateDir, SessionStore};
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

#[derive(Clone)]
pub(crate) struct AgentRuntimeConfig {
    pub(crate) agent_id: String,
    pub(crate) model: RigCompletionModel,
    pub(crate) model_profile: Option<ModelProfile>,
    pub(crate) parallel_tool_calls: bool,
    pub(crate) max_parallel_tool_calls: usize,
    pub(crate) tool_registry_builder: ToolRegistryBuilder,
    pub(crate) private_dir: PrivateDir,
    pub(crate) private_dir_id: String,
    pub(crate) session_store: SessionStore,
    pub(crate) session_db_path: PathBuf,
    pub(crate) conversation_path: PathBuf,
    pub(crate) agent_logger: AgentLogger,
    pub(crate) workspace_root: PathBuf,
}

pub(crate) struct AgentFactory {
    config: AgentRuntimeConfig,
}

impl AgentFactory {
    pub(crate) async fn create(mut config: AgentRuntimeConfig) -> Result<Self> {
        if config.agent_id.trim().is_empty() {
            return Err(Error::msg("agent id must not be empty"));
        }
        if config.private_dir_id.is_empty() {
            config.private_dir_id = config
                .private_dir
                .root
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "main".into());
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

    pub(crate) fn private_dir(&self) -> PrivateDir {
        self.config.private_dir.clone()
    }

    pub(crate) fn private_dir_id(&self) -> &str {
        &self.config.private_dir_id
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
        Ok(AutonomousAgent::new(
            self.config.agent_id.clone(),
            agent,
            AutonomousAgentServices {
                session_store: self.config.session_store.clone(),
                input_preparer: AgentInputPreparer::new(
                    self.config.private_dir.root.clone(),
                    session_dir,
                ),
                agent_logger: self.config.agent_logger.clone(),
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
                private_dir: self.config.private_dir.clone(),
                session_store: self.config.session_store.clone(),
                agent_logger: self.config.agent_logger.clone(),
                workspace_root: self.config.workspace_root.clone(),
                model_profile: self.config.model_profile.clone(),
                parallel_tool_calls: self.config.parallel_tool_calls,
                max_parallel_tool_calls: self.config.max_parallel_tool_calls,
            },
        ))
    }
}
