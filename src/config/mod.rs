use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::ops::Deref;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    pub builtins: Vec<String>,
    pub manifests: Vec<String>,
    pub command_timeout_max_ms: u64,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            builtins: vec![
                "list_files".to_string(),
                "read_file".to_string(),
                "write_file".to_string(),
                "edit_file".to_string(),
                "glob".to_string(),
                "run_command".to_string(),
            ],
            manifests: vec!["tools/**/*.yaml".to_string()],
            command_timeout_max_ms: 120_000,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ApiConfig {
    pub base_url: String,
    pub key_file: String,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://token-plan-cn.xiaomimimo.com/v1".to_string(),
            key_file: "mimo_key".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    pub model: String,
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub prompt_budget_reserve_fraction: f64,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            model: "mimo-v2.5-pro".to_string(),
            max_retries: 20,
            max_context_tokens: 128_000,
            prompt_budget_reserve_fraction: 0.25,
        }
    }
}

impl LlmConfig {
    pub fn prompt_budget_reserve_tokens(&self) -> usize {
        ((self.max_context_tokens as f64 * self.prompt_budget_reserve_fraction) as usize).max(1)
    }

    pub fn validate(&self) -> Result<()> {
        if self.max_context_tokens == 0 {
            bail!("llm.max_context_tokens must be positive");
        }
        if !(0.0..=1.0).contains(&self.prompt_budget_reserve_fraction) {
            bail!("llm.prompt_budget_reserve_fraction must be in [0, 1]");
        }
        if self.prompt_budget_reserve_tokens() >= self.max_context_tokens {
            bail!("llm.prompt_budget_reserve_fraction leaves no prompt budget");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AgentProfileConfig {
    pub context_budget_fraction: f64,
    pub max_facts: usize,
    pub system_prompt: String,
    pub identity: String,
    pub rules: Vec<String>,
    pub goal: String,
    pub output_contract: String,
}

impl AgentProfileConfig {
    pub fn main_default() -> Self {
        Self::default()
    }

    pub fn rebooter_default() -> Self {
        Self {
            context_budget_fraction: 0.5,
            max_facts: 40,
            system_prompt: DEFAULT_REBOOTER_SYSTEM_PROMPT.to_string(),
            identity: "AgentRebooter".to_string(),
            rules: vec![
                "Preserve only the facts, decisions, constraints, and recent history needed to continue the user's task.".to_string(),
                "Prefer compact, verifiable state over exhaustive transcript copying.".to_string(),
                "Keep uncertain or conflicting claims explicit instead of silently resolving them.".to_string(),
                "The rebuilt bootstrap must be valid JSON and fit within the configured size budget.".to_string(),
            ],
            goal: "Rebuild a compact valid bootstrap state for the next agent generation.".to_string(),
            output_contract: "Produce or maintain valid bootstrap JSON within the configured size limits.".to_string(),
        }
    }
}

impl Default for AgentProfileConfig {
    fn default() -> Self {
        Self {
            context_budget_fraction: 0.5,
            max_facts: 40,
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            identity: "CodingAgent".to_string(),
            rules: vec![
                "When Known facts' \"current_user_intent\" differs from the user's current intent, call remember_fact to update it.".to_string(),
                "When the task needs code or file changes, use the workspace tools; when it is informational, answer directly.".to_string(),
                "When a tool call succeeds, do NOT repeat it. Move on to the next step.".to_string(),
                "When the task is truly done, answer the user in plain text.".to_string(),
            ],
            goal: "Help the user with their request using tools when helpful, plain text when sufficient.".to_string(),
            output_contract: "Use tools through the native tool interface when needed; otherwise answer in plain text.".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RebooterConfig {
    #[serde(flatten)]
    pub profile: AgentProfileConfig,
    pub max_reboot_depth_per_user_message: usize,
    pub target_chars: usize,
    pub hard_max_chars: usize,
    pub max_builder_turns: usize,
}

impl Default for RebooterConfig {
    fn default() -> Self {
        Self {
            profile: AgentProfileConfig::rebooter_default(),
            max_reboot_depth_per_user_message: 1,
            target_chars: 8000,
            hard_max_chars: 12000,
            max_builder_turns: 8,
        }
    }
}

impl RebooterConfig {
    pub fn validate(&self) -> Result<()> {
        if self.target_chars == 0 {
            bail!("agent.rebooter.target_chars must be positive");
        }
        if self.hard_max_chars == 0 {
            bail!("agent.rebooter.hard_max_chars must be positive");
        }
        if self.target_chars > self.hard_max_chars {
            bail!("agent.rebooter.target_chars must be <= hard_max_chars");
        }
        if self.max_builder_turns == 0 {
            bail!("agent.rebooter.max_builder_turns must be positive");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    #[serde(flatten)]
    pub profile: AgentProfileConfig,
    pub rebooter: RebooterConfig,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            profile: AgentProfileConfig::main_default(),
            rebooter: RebooterConfig::default(),
        }
    }
}

impl Deref for AgentConfig {
    type Target = AgentProfileConfig;

    fn deref(&self) -> &Self::Target {
        &self.profile
    }
}

pub const DEFAULT_SYSTEM_PROMPT: &str = r#"You are a capable agent for this workspace. You can answer questions in plain text when no
edits are needed, or use tools to read, search, and change files and run commands when the user's
task requires it.

When exploring or locating code, prefer rg (ripgrep) to narrow paths and line numbers,
then read_file only for the sections you need, not whole large files unless necessary.

When the user asks you to change the codebase or produce files: prefer reading relevant paths
first, then use write_file, edit_file, or run_command as appropriate, and verify if useful.

Use private notes sparingly for useful reminders, decisions, and stable facts.
Do NOT repeat the same tool call across turns with identical arguments."#;

pub const DEFAULT_REBOOTER_SYSTEM_PROMPT: &str = r#"You rebuild a clean next-Agent bootstrap state from an oversized or exhausted agent context.

Your job is to preserve the minimum state needed for the next agent generation to continue the
user's task without carrying unnecessary transcript bulk. Keep stable facts, active constraints,
recent unresolved tool results, and concrete next actions. Drop stale exploration details,
duplicated context, and anything that can be rediscovered cheaply."#;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    #[serde(alias = "memory_space_dir")]
    pub private_dir: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            private_dir: ".dolores".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ObservabilityConfig {
    pub sqlite_path: String,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            sqlite_path: "logs/agent_runs.sqlite".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub workspace_dir: String,
    pub tools: ToolsConfig,
    pub api: ApiConfig,
    pub llm: LlmConfig,
    pub agent: AgentConfig,
    pub storage: StorageConfig,
    pub observability: ObservabilityConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            workspace_dir: ".".to_string(),
            tools: ToolsConfig::default(),
            api: ApiConfig::default(),
            llm: LlmConfig::default(),
            agent: AgentConfig::default(),
            storage: StorageConfig::default(),
            observability: ObservabilityConfig::default(),
        }
    }
}

pub fn load_app_config(path: &Path) -> Result<AppConfig> {
    if !path.exists() {
        return Ok(AppConfig::default());
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(AppConfig::default());
    }
    let config: AppConfig = serde_yaml::from_str(&text).context("config.yaml must be a mapping")?;
    config.llm.validate()?;
    config.agent.rebooter.validate()?;
    Ok(config)
}

pub fn resolve_workspace_path(base: &Path, value: &str) -> PathBuf {
    let p = PathBuf::from(value);
    if p.is_absolute() { p } else { base.join(p) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_use_local_test_assets() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.api.key_file, "mimo_key");
        assert_eq!(cfg.tools.manifests, vec!["tools/**/*.yaml"]);
        assert!(cfg.tools.builtins.contains(&"read_file".to_string()));
        assert_eq!(cfg.agent.identity, "CodingAgent");
        assert!(cfg.agent.system_prompt.contains("capable agent"));
    }

    #[test]
    fn agent_prompt_fields_can_be_overridden() {
        let cfg: AppConfig = serde_yaml::from_str(
            r#"
agent:
  system_prompt: custom system
  identity: CustomAgent
  rules:
    - custom rule
  goal: custom goal
  output_contract: custom output
"#,
        )
        .unwrap();
        assert_eq!(cfg.agent.system_prompt, "custom system");
        assert_eq!(cfg.agent.identity, "CustomAgent");
        assert_eq!(cfg.agent.rules, vec!["custom rule"]);
        assert_eq!(cfg.agent.goal, "custom goal");
        assert_eq!(cfg.agent.output_contract, "custom output");
    }

    #[test]
    fn rebooter_fields_can_be_overridden() {
        let cfg: AppConfig = serde_yaml::from_str(
            r#"
agent:
  rebooter:
    system_prompt: rebuild system
    identity: Rebuilder
    rules:
      - rebuild rule
    goal: rebuild goal
    output_contract: rebuild output
    context_budget_fraction: 0.25
    max_facts: 12
    max_reboot_depth_per_user_message: 2
    target_chars: 3000
    hard_max_chars: 5000
    max_builder_turns: 4
"#,
        )
        .unwrap();
        let rebooter = &cfg.agent.rebooter;
        assert_eq!(rebooter.profile.system_prompt, "rebuild system");
        assert_eq!(rebooter.profile.identity, "Rebuilder");
        assert_eq!(rebooter.profile.rules, vec!["rebuild rule"]);
        assert_eq!(rebooter.profile.goal, "rebuild goal");
        assert_eq!(rebooter.profile.output_contract, "rebuild output");
        assert_eq!(rebooter.profile.context_budget_fraction, 0.25);
        assert_eq!(rebooter.profile.max_facts, 12);
        assert_eq!(rebooter.max_reboot_depth_per_user_message, 2);
        assert_eq!(rebooter.target_chars, 3000);
        assert_eq!(rebooter.hard_max_chars, 5000);
        assert_eq!(rebooter.max_builder_turns, 4);
    }
}
