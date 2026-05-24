use anyhow::{Result, bail};
use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_yaml::value::{Tag, TaggedValue};
use serde_yaml::{Mapping, Value as YamlValue};
use std::ops::Deref;

pub const DEFAULT_SYSTEM_PROMPT: &str = r#"You are a capable agent for this workspace. You can answer questions in plain text when no
edits are needed, or use tools to read, search, and change files and run commands when the user's
task requires it.

When exploring or locating code, prefer rg (ripgrep) to narrow paths and line numbers,
then read_file only for the sections you need, not whole large files unless necessary.

When the user asks you to change the codebase or produce files: prefer reading relevant paths
first, then use write_file, edit_file, patch_file, or shell_command as appropriate, and verify if useful.

Use update_agent_state sparingly when the durable goal or progress materially changes.
Use private notes sparingly for useful reminders, decisions, and stable facts.
For interactive or persistent processes, call the Dolores pfs tool directly with JSON actions; never run pfs as a shell command through shell_command."#;

pub const DEFAULT_REBUILDER_SYSTEM_PROMPT: &str = r#"You rebuild a clean next-Agent wake-up state from an oversized or exhausted agent context.

Your job is to inspect the saved session state, active history, complete conversation log, and archived context as needed, preserve only the minimum durable state needed for continuation, and write a compact validated bootstrap JSON object.

Do not reconstruct conversation history. Do not plan the next agent's work beyond describing the current progress."#;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct AgentProfileConfig {
    pub model: ModelRefConfig,
    pub max_facts: usize,
    pub system_prompt: String,
    pub identity: String,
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

    pub fn rebuilder_default() -> Self {
        Self {
            model: ModelRefConfig::default(),
            max_facts: 40,
            system_prompt: DEFAULT_REBUILDER_SYSTEM_PROMPT.to_string(),
            identity: "ContextRebuilder".to_string(),
            rules: vec![
                "Write only goal and progress into the bootstrap JSON unless validation requires otherwise.".to_string(),
                "The goal is the user's durable final objective, not a short-term tool step.".to_string(),
                "Progress should say what has already happened and what situation the next agent is waking up to.".to_string(),
                "Use the conversation.jsonl path from the rebuild task for targeted history lookup; prefer rg/read_file over loading huge files.".to_string(),
                "Do not reconstruct or preserve history; the next agent can inspect archives if needed.".to_string(),
            ],
        }
    }
}

impl Default for AgentProfileConfig {
    fn default() -> Self {
        Self {
            model: ModelRefConfig::default(),
            max_facts: 40,
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            identity: "CodingAgent".to_string(),
            rules: vec![
                "When the durable goal or progress materially changes, call update_agent_state. Do not update it for minor observations or transient tool output.".to_string(),
                "When the task needs code or file changes, use the workspace tools; when it is informational, answer directly.".to_string(),
                "Use pfs by calling the pfs tool directly, never by running a pfs command inside shell_command.".to_string(),
                "When using computer-control, observe the current screen again after each computer-control action before deciding the next action. Avoid chaining multiple computer-control actions from stale visual state because any action can change the screen.".to_string(),
                "When the task is truly done, answer the user in plain text.".to_string(),
            ],
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct RebootArtifactsConfig {
    pub bootstrap_working_path: String,
}

impl Default for RebootArtifactsConfig {
    fn default() -> Self {
        Self {
            bootstrap_working_path: "${private_dir}/artifacts/next-agent-bootstrap.json"
                .to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct BootstrapSchemaConfig {
    pub max_goal_chars: usize,
    pub max_progress_chars: usize,
}

impl Default for BootstrapSchemaConfig {
    fn default() -> Self {
        Self {
            max_goal_chars: 4000,
            max_progress_chars: 8000,
        }
    }
}

impl BootstrapSchemaConfig {
    pub fn validate(&self) -> Result<()> {
        let fields = [
            ("max_goal_chars", self.max_goal_chars),
            ("max_progress_chars", self.max_progress_chars),
        ];
        for (name, value) in fields {
            if value == 0 {
                bail!("agent.rebuilder.schema.{name} must be positive");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct RebuilderConfig {
    #[serde(flatten)]
    pub profile: AgentProfileConfig,
    pub target_chars: usize,
    pub hard_max_chars: usize,
    pub max_builder_turns: usize,
    pub artifacts: RebootArtifactsConfig,
    pub schema: BootstrapSchemaConfig,
}

impl Default for RebuilderConfig {
    fn default() -> Self {
        Self {
            profile: AgentProfileConfig::rebuilder_default(),
            target_chars: 8000,
            hard_max_chars: 12000,
            max_builder_turns: 8,
            artifacts: RebootArtifactsConfig::default(),
            schema: BootstrapSchemaConfig::default(),
        }
    }
}

impl RebuilderConfig {
    pub fn validate(&self) -> Result<()> {
        if self.target_chars == 0 {
            bail!("agent.rebuilder.target_chars must be positive");
        }
        if self.hard_max_chars == 0 {
            bail!("agent.rebuilder.hard_max_chars must be positive");
        }
        if self.target_chars > self.hard_max_chars {
            bail!("agent.rebuilder.target_chars must be <= hard_max_chars");
        }
        if self.max_builder_turns == 0 {
            bail!("agent.rebuilder.max_builder_turns must be positive");
        }
        if self.artifacts.bootstrap_working_path.trim().is_empty() {
            bail!("agent.rebuilder.artifacts.bootstrap_working_path must not be empty");
        }
        self.profile.validate("agent.rebuilder")?;
        self.schema.validate()?;
        Ok(())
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
    pub rebuilder: RebuilderConfig,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            profile: AgentProfileConfig::main_default(),
            rebuilder: RebuilderConfig::default(),
        }
    }
}

impl AgentConfig {
    pub fn validate(&self) -> Result<()> {
        self.profile.validate("agent")?;
        self.rebuilder.validate()?;
        Ok(())
    }
}

impl Deref for AgentConfig {
    type Target = AgentProfileConfig;

    fn deref(&self) -> &Self::Target {
        &self.profile
    }
}
