use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct LlmConfig {
    pub model: String,
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    pub parallel_tool_calls: Option<bool>,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            model: "mimo-v2.5-pro".to_string(),
            max_retries: 20,
            max_context_tokens: 128_000,
            max_completion_tokens: 1024,
            parallel_tool_calls: None,
        }
    }
}

impl LlmConfig {
    pub fn validate(&self) -> Result<()> {
        if self.max_context_tokens == 0 {
            bail!("llm.max_context_tokens must be positive");
        }
        if self.max_completion_tokens == 0 {
            bail!("llm.max_completion_tokens must be positive");
        }
        if self.max_completion_tokens >= self.max_context_tokens {
            bail!("llm.max_completion_tokens must be smaller than max_context_tokens");
        }
        Ok(())
    }
}
