use crate::{Error, Result};
use anyhow::anyhow;
use rig_core::client::CompletionClient;
use rig_core::providers::openai;

pub type RigCompletionModel = openai::completion::CompletionModel;

#[derive(Debug, Clone)]
pub struct ModelProfile {
    pub model_id: String,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
}

impl ModelProfile {
    pub fn new(
        model_id: String,
        max_context_tokens: usize,
        max_completion_tokens: usize,
    ) -> Result<Self> {
        if model_id.trim().is_empty() {
            return Err(Error::msg("model_id must not be empty"));
        }
        if max_context_tokens == 0 || max_completion_tokens >= max_context_tokens {
            return Err(Error::msg("invalid model token limits"));
        }
        Ok(Self {
            model_id,
            max_context_tokens,
            max_completion_tokens,
        })
    }
}

pub fn create_openai_completion_model(
    base_url: impl Into<String>,
    api_key: impl Into<String>,
    model: impl Into<String>,
) -> Result<RigCompletionModel> {
    let client = openai::CompletionsClient::builder()
        .api_key(api_key.into())
        .base_url(base_url.into())
        .build()
        .map_err(|err| anyhow!("failed to build Rig OpenAI client: {err}"))?;
    Ok(client.completion_model(model.into()))
}
