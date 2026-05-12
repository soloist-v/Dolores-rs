use anyhow::{Result, bail};
use serde::Deserialize;
use std::ops::Deref;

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
