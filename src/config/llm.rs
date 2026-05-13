use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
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
