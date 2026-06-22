use crate::agent::{
    AgentInputPreparer, AgentLogger, AgentManager, AutonomousAgent, AutonomousAgentServices,
    ExecutionAgent, ExecutionAgentServices,
};
use crate::config::{AppConfig, ConfigTemplateContext, McpConfig};
use crate::context::AgentContext;
use crate::model::{ModelProfile, RigCompletionModel};
use crate::storage::{PrivateDir, SessionStore};
use crate::tools::{LoadedToolSpecCfg, PfsToolRuntime, ToolRegistry, load_configured_tools};
use crate::utils::AsPosixPath;
use crate::{Error, Result};
use std::path::PathBuf;
use tracing::error;

#[derive(Clone)]
pub struct ToolRegistryBuilder {
    config_context: ConfigTemplateContext,
    global_pool: sqlx::SqlitePool,
    pfs_runtime: PfsToolRuntime,
    agent_manager: AgentManager,
    tool_specs: Vec<LoadedToolSpecCfg>,
    command_timeout_max_ms: u64,
    mcp_config: McpConfig,
}

impl ToolRegistryBuilder {
    pub fn new(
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

    pub fn without_tool(mut self, name: &str) -> Self {
        self.tool_specs.retain(|spec| spec.name().trim() != name);
        self
    }

    pub async fn to_tool_registry(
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
pub struct AgentRuntimeConfig {
    pub agent_id: String,
    pub model: RigCompletionModel,
    pub model_profile: Option<ModelProfile>,
    pub parallel_tool_calls: bool,
    pub max_parallel_tool_calls: usize,
    pub tool_registry_builder: ToolRegistryBuilder,
    pub private_dir: PrivateDir,
    pub private_dir_id: String,
    pub session_store: SessionStore,
    pub session_db_path: PathBuf,
    pub conversation_path: PathBuf,
    pub agent_logger: AgentLogger,
    pub workspace_root: Option<PathBuf>,
    pub app_config: Option<AppConfig>,
}

pub struct AgentFactory {
    config: AgentRuntimeConfig,
}

impl AgentFactory {
    pub async fn create(mut config: AgentRuntimeConfig) -> Result<Self> {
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

    pub fn config(&self) -> &AgentRuntimeConfig {
        &self.config
    }

    pub fn set_model(&mut self, model: RigCompletionModel, model_profile: ModelProfile) {
        self.config.model = model;
        self.config.model_profile = Some(model_profile);
    }

    pub fn private_dir(&self) -> PrivateDir {
        self.config.private_dir.clone()
    }

    pub fn private_dir_id(&self) -> &str {
        &self.config.private_dir_id
    }

    pub fn create_context(
        &self,
        system_prompt: &str,
        identity: &str,
        rules: Vec<String>,
    ) -> AgentContext {
        let workspace = self
            .config
            .workspace_root
            .as_ref()
            .map(|root| root.as_posix_path())
            .unwrap_or_else(|| {
                error!(
                    "AgentFactory workspace_root is missing; falling back to current working directory for AgentContext workspace"
                );
                std::env::current_dir().map(|path| path.as_posix_path()).unwrap_or_else(|err| {
                    error!(
                        error = %err,
                        "failed to resolve current working directory for AgentContext workspace fallback; using '.'"
                    );
                    ".".to_string()
                })
            });
        let context = AgentContext::new_with_workspace(system_prompt, identity, rules, workspace);
        context
    }

    pub async fn create_execution_agent(&self, context: AgentContext) -> Result<ExecutionAgent> {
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

    pub async fn create_autonomous_agent(&self, context: AgentContext) -> Result<AutonomousAgent> {
        let agent = self.create_execution_agent(context).await?;
        let session_dir = self
            .config
            .session_db_path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("session database path must have a parent directory"))?
            .to_path_buf();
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
            },
        ))
    }
}
