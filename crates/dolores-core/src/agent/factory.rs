use crate::agent::builder::AgentBootstrapState;
use crate::agent::{EventHandler, ExecutionAgent, ExecutionAgentServices, estimate_request_tokens};
use crate::config::{AppConfig, BootstrapSchemaConfig, RebootArtifactsConfig};
use crate::context::AgentContext;
use crate::model::{ModelClient, ModelProfile};
use crate::storage::{PrivateDir, SessionStore};
use crate::tools::ToolRegistry;
use crate::{Error, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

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
    pub model: ModelClient,
    pub model_profile: Option<ModelProfile>,
    pub tool_registry: Option<ToolRegistry>,
    pub private_dir: Option<PrivateDir>,
    pub private_dir_base: Option<PathBuf>,
    pub private_dir_id: String,
    pub session_store: Option<SessionStore>,
    pub on_event: Option<EventHandler>,
    pub enable_virtual_tools: bool,
    pub context_budget_fraction: f64,
    pub context_slack_tokens: usize,
    pub override_max_prompt_tokens: Option<usize>,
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
        if config.private_dir.is_none() {
            let id = if config.private_dir_id.is_empty() {
                Uuid::new_v4().simple().to_string()
            } else {
                config.private_dir_id.clone()
            };
            let base = config
                .private_dir_base
                .clone()
                .unwrap_or_else(|| PathBuf::from(".private_dirs"));
            config.private_dir = Some(PrivateDir::create(base.join(&id)).await?);
            config.private_dir_id = id;
        } else if config.private_dir_id.is_empty()
            && let Some(pd) = &config.private_dir
        {
            config.private_dir_id = pd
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

    pub fn set_model(&mut self, model: ModelClient, model_profile: ModelProfile) {
        self.config.model = model;
        self.config.model_profile = Some(model_profile);
    }

    pub fn private_dir(&self) -> Option<PrivateDir> {
        self.config.private_dir.clone()
    }

    pub fn private_dir_id(&self) -> &str {
        &self.config.private_dir_id
    }

    pub fn prompt_token_limit(&self) -> Result<Option<usize>> {
        if let Some(v) = self.config.override_max_prompt_tokens {
            return Ok(Some(v));
        }
        let Some(profile) = &self.config.model_profile else {
            return Ok(None);
        };
        let prompt_budget = profile
            .max_context_tokens
            .saturating_sub(profile.max_completion_tokens)
            .saturating_sub(self.config.context_slack_tokens);
        if prompt_budget == 0 {
            return Err(Error::msg(
                "model prompt budget must be positive after reserve",
            ));
        }
        Ok(Some(
            ((prompt_budget as f64) * self.config.context_budget_fraction)
                .floor()
                .max(1.0) as usize,
        ))
    }

    pub fn create_context(
        &self,
        system_prompt: &str,
        identity: &str,
        rules: Vec<String>,
    ) -> AgentContext {
        let mut context = AgentContext::new(system_prompt, identity, rules, self.config.max_facts);
        if let Some(root) = &self.config.workspace_root {
            context.set_workspace(path_prompt_string(root));
        }
        context
    }

    pub fn create_execution_agent(&self, context: AgentContext) -> ExecutionAgent {
        let factory = self.clone();
        let checker = Arc::new(move |request: &Value| -> Result<()> {
            let Some(limit) = factory.prompt_token_limit()? else {
                return Ok(());
            };
            let estimated = estimate_request_tokens(request);
            if estimated > limit {
                return Err(Error::context_limit(
                    Some(estimated),
                    Some(limit),
                    "local",
                    "",
                ));
            }
            Ok(())
        });
        ExecutionAgent::new(
            context,
            self.config.model.clone(),
            ExecutionAgentServices {
                tool_registry: self.config.tool_registry.clone(),
                private_dir: self.config.private_dir.clone(),
                session_store: self.config.session_store.clone(),
                on_event: self.config.on_event.clone(),
                enable_virtual_tools: self.config.enable_virtual_tools,
                before_model_call: Some(checker),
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
            context.set_workspace(path_prompt_string(root));
        }
        context
    }
}

fn path_prompt_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
