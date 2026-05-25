use crate::Result;
use crate::agent::builder::AgentBootstrapState;
use crate::agent::{ExecutionAgent, ExecutionAgentServices};
use crate::config::{AppConfig, BootstrapSchemaConfig, RebootArtifactsConfig};
use crate::context::AgentContext;
use crate::model::{ModelProfile, RigCompletionModel};
use crate::storage::{AgentRunLogger, PrivateDir, SessionStore};
use crate::tools::ToolRegistry;
use crate::utils::AsPosixPath;
use std::path::PathBuf;
use tracing::error;

#[derive(Debug, Clone)]
pub struct RebuildBudget {
    pub target_chars: usize,
    pub hard_max_chars: usize,
    pub max_builder_turns: usize,
    pub artifacts: RebootArtifactsConfig,
    pub schema: BootstrapSchemaConfig,
}

impl Default for RebuildBudget {
    fn default() -> Self {
        Self {
            target_chars: 8000,
            hard_max_chars: 12000,
            max_builder_turns: 8,
            artifacts: RebootArtifactsConfig::default(),
            schema: BootstrapSchemaConfig::default(),
        }
    }
}

#[derive(Clone)]
pub struct AgentRuntimeConfig {
    pub model: RigCompletionModel,
    pub model_profile: Option<ModelProfile>,
    pub parallel_tool_calls: Option<bool>,
    pub tool_registry: Option<ToolRegistry>,
    pub private_dir: PrivateDir,
    pub private_dir_id: String,
    pub session_store: SessionStore,
    pub run_logger: AgentRunLogger,
    pub rebuild_budget: RebuildBudget,
    pub workspace_root: Option<PathBuf>,
    pub app_config: Option<AppConfig>,
    pub max_facts: Option<usize>,
}

#[derive(Clone)]
pub struct AgentFactory {
    config: AgentRuntimeConfig,
}

impl AgentFactory {
    pub async fn create(mut config: AgentRuntimeConfig) -> Result<Self> {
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
        let context = AgentContext::new_with_workspace(
            system_prompt,
            identity,
            rules,
            self.config.max_facts,
            workspace,
        );
        context
    }

    pub fn create_execution_agent(&self, context: AgentContext) -> ExecutionAgent {
        ExecutionAgent::new(
            context,
            self.config.model.clone(),
            ExecutionAgentServices {
                tool_registry: self.config.tool_registry.clone(),
                private_dir: self.config.private_dir.clone(),
                session_store: self.config.session_store.clone(),
                run_logger: self.config.run_logger.clone(),
                workspace_root: self.config.workspace_root.clone(),
                model_profile: self.config.model_profile.clone(),
                parallel_tool_calls: self.config.parallel_tool_calls,
            },
        )
    }

    pub fn create_context_from_bootstrap(&self, state: AgentBootstrapState) -> AgentContext {
        let profile = self
            .config
            .app_config
            .as_ref()
            .map(|cfg| cfg.agent.profile.clone())
            .unwrap_or_default();
        let mut context = self.create_context(
            &profile.system_prompt,
            &profile.identity,
            profile.rules.clone(),
        );
        state.apply_to_context(&mut context);
        if let Some(root) = &self.config.workspace_root {
            context.set_workspace(root.as_posix_path());
        }
        context
    }
}
