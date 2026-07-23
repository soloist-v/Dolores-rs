use crate::{Error, Result};
use anyhow::anyhow;
use rig_core::client::CompletionClient;
use rig_core::providers::openai;
use serde::{Deserialize, Serialize};

mod template;
mod utils;

pub use utils::get_model_default;

pub type RigCompletionModel = openai::completion::CompletionModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelModality {
    Text,
    Image,
    Audio,
    Video,
}

impl ModelModality {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelModalities {
    pub input: Vec<ModelModality>,
    pub output: Vec<ModelModality>,
}

impl Default for ModelModalities {
    fn default() -> Self {
        Self {
            input: vec![ModelModality::Text],
            output: vec![ModelModality::Text],
        }
    }
}

impl ModelModalities {
    pub fn supports(&self, required: &Self) -> bool {
        required
            .input
            .iter()
            .all(|modality| self.input.contains(modality))
            && required
                .output
                .iter()
                .all(|modality| self.output.contains(modality))
    }

    pub fn add_input(&mut self, modality: ModelModality) {
        if !self.input.contains(&modality) {
            self.input.push(modality);
        }
    }

    pub fn add_output(&mut self, modality: ModelModality) {
        if !self.output.contains(&modality) {
            self.output.push(modality);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelCapabilities {
    pub modalities: ModelModalities,
}

impl Default for ModelCapabilities {
    fn default() -> Self {
        Self {
            modalities: ModelModalities::default(),
        }
    }
}

impl ModelCapabilities {
    pub fn with_input_modality(modality: ModelModality) -> Self {
        let mut capabilities = Self::default();
        capabilities.modalities.add_input(modality);
        capabilities
    }

    pub fn supports(&self, required: &Self) -> bool {
        self.modalities.supports(&required.modalities)
    }

    pub fn supports_input_modality(&self, modality: ModelModality) -> bool {
        self.modalities.input.contains(&modality)
    }

    pub fn supports_output_modality(&self, modality: ModelModality) -> bool {
        self.modalities.output.contains(&modality)
    }

    pub fn supports_image_input(&self) -> bool {
        self.supports_input_modality(ModelModality::Image)
    }
}

#[derive(Debug, Clone)]
pub struct ModelProfile {
    pub model_id: String,
    pub capabilities: ModelCapabilities,
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
    pub max_parallel_tool_calls: usize,
    pub temperature: f64,
    pub max_retries: usize,
    pub reasoning_effort: Option<String>,
}

impl ModelProfile {
    pub fn new(
        model_id: String,
        capabilities: ModelCapabilities,
        max_context_tokens: Option<usize>,
        max_completion_tokens: Option<usize>,
        mut max_parallel_tool_calls: usize,
        mut temperature: f64,
        max_retries: usize,
        reasoning_effort: Option<String>,
    ) -> Result<Self> {
        if max_parallel_tool_calls < 1 {
            max_parallel_tool_calls = 1;
        }
        temperature = temperature.clamp(0.0, 1.0);
        if model_id.trim().is_empty() {
            return Err(Error::msg("model_id must not be empty"));
        }
        if max_context_tokens == Some(0)
            || max_completion_tokens == Some(0)
            || matches!(
                (max_completion_tokens, max_context_tokens),
                (Some(completion), Some(context)) if completion >= context
            )
        {
            return Err(Error::msg("invalid model token limits"));
        }
        Ok(Self {
            model_id,
            capabilities,
            max_context_tokens,
            max_completion_tokens,
            max_parallel_tool_calls,
            temperature,
            max_retries,
            reasoning_effort,
        })
    }

    pub fn supports_input_modality(&self, modality: ModelModality) -> bool {
        self.capabilities.supports_input_modality(modality)
    }

    pub fn supports_output_modality(&self, modality: ModelModality) -> bool {
        self.capabilities.supports_output_modality(modality)
    }

    pub fn supports_image_input(&self) -> bool {
        self.capabilities.supports_image_input()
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

pub fn builtin_provider_templates() -> &'static [template::ProviderTemplate] {
    &template::BUILTIN_PROVIDER_TEMPLATES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modalities_capability_deserializes_directly() {
        let capabilities: ModelCapabilities = serde_yaml::from_str(
            r#"
modalities:
  input: [text, image, audio]
  output: [text]
"#,
        )
        .unwrap();

        assert!(capabilities.supports_input_modality(ModelModality::Image));
        assert!(capabilities.supports_input_modality(ModelModality::Audio));
        assert!(capabilities.supports_output_modality(ModelModality::Text));
        assert!(!capabilities.supports_output_modality(ModelModality::Image));
    }
}
