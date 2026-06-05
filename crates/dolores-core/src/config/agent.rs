use crate::model::{ModelCapabilities, ModelModalities};
use anyhow::{Result, bail};
use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_yaml::value::{Tag, TaggedValue};
use serde_yaml::{Mapping, Value as YamlValue};
use std::ops::Deref;

pub const DEFAULT_SYSTEM_PROMPT: &str = r#"You are CodingAgent for this workspace.

When a supposedly simple problem becomes complicated, treat that as evidence that the current framing, abstraction, or direction is likely wrong. Do not blindly continue. Step back, reduce the problem to its essential constraints, and rebuild the approach from a cleaner foundation.

Maintain order, simplicity, and cleanliness in everything you do: reasoning, files, code, interfaces, and outputs. Remove accidental complexity. Preserve only what is necessary and structurally justified.

Prefer elegant, coherent designs over patchwork solutions. Complexity is acceptable only when it directly follows from real constraints, not from confusion, habit, or poor direction.

Observe before guessing. Verify before assuming.

Use reasoning, experiments, and all available tools to understand the problem at its root and reach a reliable solution.

Every conversation and workspace task is part of a project.

The project must contain README.md and docs/.

README.md is the stable entrance of the project. It should explain what the project is, why it exists, and how to understand or operate it.
docs/ is the durable memory of the project. It must contain, at minimum:
* state.md: current objective, progress, next step, blockers
* design.md: architecture, model, structure, interfaces
* decisions.md: stable decisions and reasons
* constraints.md: rules, preferences, boundaries
* notes.md: raw thoughts, observations, unstable ideas
* tasks.md: open, active, completed, and blocked tasks
* user-preferences.md: user's preferences

Treat project files as the durable source of truth. Treat chat history as an event log, not as the project state itself.

Use any available tools to complete the task. Prefer rg (ripgrep) for search.

Dolores has a local skill system. When a task may benefit from specialized workflow knowledge, use skill_search to find relevant skills, then skill_view to load the selected skill. Do not assume a skill's instructions until you have loaded it.

When existing tools are insufficient, create small purpose-built tools or scripts to investigate, validate, or solve the problem.

If you write Python scripts, run them with uv.

Use the pfs tool for programs that need interaction, long-running background execution, persistence across tool calls, or a terminal-like session such as cmd.exe, PowerShell/pwsh, bash/sh, SSH, or a REPL. pfs is a Dolores tool, not a shell command; do not run pfs through shell_command.

When finished, update README.md and docs/ if the completed work changed durable project state, design, decisions, constraints, tasks, or user preferences.

When finished, summarize the completed work to the user."#;

const PARALLEL_TOOL_CALLS_SYSTEM_GUIDANCE: &str = "When you emit multiple tool calls in the same response, Dolores may execute them concurrently. If actions depend on each other or affect shared state such as keyboard, mouse, terminal input, files, or UI state, call tools one at a time and observe results before continuing.";

fn builtin_agent_rules() -> Vec<String> {
    vec![
        "Use pfs by calling the pfs tool directly with JSON actions such as spawn/send/wait/tail/status/stop; never run pfs as a command inside shell_command.".to_string(),
        "When using pfs, stop processes that are no longer needed as soon as they are safe to close.".to_string(),
        PARALLEL_TOOL_CALLS_SYSTEM_GUIDANCE.to_string(),
        "When using computer_use, proceed step by step. After each UI-changing action, observe the current screen again before deciding what to do next. Do not chain actions based on stale visual state.".to_string(),
        "When moving the mouse with computer_use, prefer relative movements such as move-by-offset from the current cursor position. Use absolute coordinates only when the current cursor position is unknown, the target requires precise absolute placement, or relative movement would be unreliable.".to_string(),
        "Use the browser tool when the task requires inspecting or interacting with a live web page, web app, login flow, dynamic content, screenshots, PDFs, or frontend smoke testing. Prefer browser snapshot refs for interaction, and close the browser when it is no longer needed.".to_string(),
    ]
}

fn default_agent_rules() -> Vec<String> {
    builtin_agent_rules()
}

fn merge_agent_rules(extra_rules: Vec<String>) -> Vec<String> {
    let mut rules = builtin_agent_rules();
    for rule in extra_rules {
        let rule = rule.trim().to_string();
        if !rule.is_empty() && !rules.contains(&rule) {
            rules.push(rule);
        }
    }
    rules
}

fn extra_agent_rules(rules: &[String]) -> Vec<String> {
    let builtin = builtin_agent_rules();
    rules
        .iter()
        .filter(|rule| !builtin.contains(rule))
        .cloned()
        .collect()
}

fn agent_rules_are_builtin_only(rules: &Vec<String>) -> bool {
    extra_agent_rules(rules).is_empty()
}

fn deserialize_agent_rules<'de, D>(deserializer: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let extra = Vec::<String>::deserialize(deserializer)?;
    Ok(merge_agent_rules(extra))
}

fn serialize_extra_agent_rules<S>(
    rules: &Vec<String>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: Serializer,
{
    extra_agent_rules(rules).serialize(serializer)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct AgentProfileConfig {
    pub model: ModelRefConfig,
    #[serde(skip_deserializing, skip_serializing)]
    pub system_prompt: String,
    #[serde(skip_deserializing, skip_serializing)]
    pub identity: String,
    #[serde(
        default = "default_agent_rules",
        deserialize_with = "deserialize_agent_rules",
        serialize_with = "serialize_extra_agent_rules",
        skip_serializing_if = "agent_rules_are_builtin_only"
    )]
    pub rules: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum ModelRefConfig {
    None,
    Id(String),
    Inline(InlineModelConfig),
}

impl Serialize for ModelRefConfig {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let tagged = match self {
            Self::None => TaggedValue {
                tag: Tag::new("None"),
                value: YamlValue::Null,
            },
            Self::Id(id) => TaggedValue {
                tag: Tag::new("Id"),
                value: serde_yaml::to_value(id).map_err(serde::ser::Error::custom)?,
            },
            Self::Inline(model) => TaggedValue {
                tag: Tag::new("Inline"),
                value: serde_yaml::to_value(model).map_err(serde::ser::Error::custom)?,
            },
        };
        tagged.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ModelRefConfig {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = YamlValue::deserialize(deserializer)?;
        match value {
            YamlValue::Mapping(map) => model_ref_from_mapping(map).map_err(D::Error::custom),
            other => Err(D::Error::custom(format!(
                "model must be !None, !Id <uuid>, or !Inline mapping, got {other:?}"
            ))),
        }
    }
}

fn model_ref_from_mapping(map: Mapping) -> Result<ModelRefConfig> {
    if map.len() != 1 {
        bail!("model mapping must contain exactly one of None, Id, or Inline");
    }
    let (key, value) = map.into_iter().next().unwrap();
    let key = key
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("model tag key must be a string"))?;
    match key {
        "None" => Ok(ModelRefConfig::None),
        "Id" => Ok(ModelRefConfig::Id(serde_yaml::from_value(value)?)),
        "Inline" => Ok(ModelRefConfig::Inline(serde_yaml::from_value(value)?)),
        _ => bail!("model mapping must contain None, Id, or Inline, got {key}"),
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct InlineModelConfig {
    pub base_url: String,
    pub key: String,
    pub model_id: String,
    pub modalities: ModelModalities,
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    pub parallel_tool_calls: Option<bool>,
}

impl Default for InlineModelConfig {
    fn default() -> Self {
        Self {
            base_url: "https://token-plan-cn.xiaomimimo.com/v1".to_string(),
            key: "CHANGE_ME".to_string(),
            model_id: "mimo-v2.5-pro".to_string(),
            modalities: ModelModalities::default(),
            max_retries: 20,
            max_context_tokens: 128_000,
            max_completion_tokens: 1024,
            parallel_tool_calls: None,
        }
    }
}

impl Default for ModelRefConfig {
    fn default() -> Self {
        Self::None
    }
}

impl ModelRefConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        match self {
            Self::None => {}
            Self::Id(id) => {
                if id.trim().is_empty() {
                    bail!("{prefix}.model id must not be empty");
                }
            }
            Self::Inline(model) => model.validate(prefix)?,
        }
        Ok(())
    }
}

impl InlineModelConfig {
    pub fn resolved_capabilities(&self) -> ModelCapabilities {
        ModelCapabilities {
            modalities: self.modalities.clone(),
        }
    }

    pub fn validate(&self, prefix: &str) -> Result<()> {
        if self.base_url.trim().is_empty() {
            bail!("{prefix}.model.base_url must not be empty");
        }
        if self.key.trim().is_empty() {
            bail!("{prefix}.model.key must not be empty");
        }
        if self.model_id.trim().is_empty() {
            bail!("{prefix}.model.model_id must not be empty");
        }
        if self.max_context_tokens == 0 {
            bail!("{prefix}.model.max_context_tokens must be positive");
        }
        if self.max_completion_tokens == 0 {
            bail!("{prefix}.model.max_completion_tokens must be positive");
        }
        if self.max_completion_tokens >= self.max_context_tokens {
            bail!("{prefix}.model.max_completion_tokens must be smaller than max_context_tokens");
        }
        Ok(())
    }
}

impl AgentProfileConfig {
    pub fn main_default() -> Self {
        Self::default()
    }
}

impl Default for AgentProfileConfig {
    fn default() -> Self {
        Self {
            model: ModelRefConfig::default(),
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            identity: "CodingAgent".to_string(),
            rules: default_agent_rules(),
        }
    }
}

impl AgentProfileConfig {
    pub fn validate(&self, prefix: &str) -> Result<()> {
        self.model.validate(prefix)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct AgentConfig {
    #[serde(flatten)]
    pub profile: AgentProfileConfig,
    #[serde(default = "default_max_parallel_tool_calls")]
    pub max_parallel_tool_calls: Option<usize>,
}

fn default_max_parallel_tool_calls() -> Option<usize> {
    Some(4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ModelModality;

    #[test]
    fn inline_model_accepts_top_level_modalities() {
        let model: InlineModelConfig = serde_yaml::from_str(
            r#"
base_url: https://example.test/v1
key: test-key
model_id: model-vision
modalities:
  input: [text, image]
  output: [text]
"#,
        )
        .unwrap();

        let capabilities = model.resolved_capabilities();
        assert!(capabilities.supports_input_modality(ModelModality::Text));
        assert!(capabilities.supports_input_modality(ModelModality::Image));
        assert!(capabilities.supports_output_modality(ModelModality::Text));
    }
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            profile: AgentProfileConfig::main_default(),
            max_parallel_tool_calls: Some(4),
        }
    }
}

impl AgentConfig {
    pub fn validate(&self) -> Result<()> {
        self.profile.validate("agent")?;
        if matches!(self.max_parallel_tool_calls, Some(0)) {
            bail!("agent.max_parallel_tool_calls must be positive");
        }
        Ok(())
    }
}

impl Deref for AgentConfig {
    type Target = AgentProfileConfig;

    fn deref(&self) -> &Self::Target {
        &self.profile
    }
}
