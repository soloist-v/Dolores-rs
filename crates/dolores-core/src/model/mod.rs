use crate::{Error, Result};
use anyhow::anyhow;
use rig_core::client::CompletionClient;
use rig_core::providers::openai;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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
    pub additional_params: Value,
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
        additional_params: Value,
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
        if !additional_params.is_object() {
            return Err(Error::msg("model additional params must be a JSON object"));
        }
        Ok(Self {
            model_id,
            capabilities,
            max_context_tokens,
            max_completion_tokens,
            max_parallel_tool_calls,
            temperature,
            max_retries,
            additional_params,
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

pub fn merge_additional_params(defaults: &Value, overrides: &Value) -> Value {
    let mut merged = defaults.as_object().cloned().unwrap_or_else(Map::new);
    merge_json_objects(&mut merged, overrides.as_object());
    Value::Object(merged)
}

/// Retain only values described by the model's additional-parameter schema.
/// Session values are overrides, so omitted fields deliberately stay omitted
/// and continue to inherit the model default at execution time.
pub fn normalize_additional_params(schema: &Value, params: &Value) -> Value {
    let normalized = normalize_additional_param_object(schema, params.as_object());
    Value::Object(normalized)
}

fn normalize_additional_param_object(
    schema: &Value,
    params: Option<&Map<String, Value>>,
) -> Map<String, Value> {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Map::new();
    };
    let Some(params) = params else {
        return Map::new();
    };

    let mut normalized = Map::new();
    for (key, property_schema) in properties {
        let Some(value) = params.get(key) else {
            continue;
        };
        if let Some(value) = normalize_additional_param_value(property_schema, value) {
            normalized.insert(key.clone(), value);
        }
    }
    normalized
}

fn normalize_additional_param_value(schema: &Value, value: &Value) -> Option<Value> {
    if schema
        .get("properties")
        .and_then(Value::as_object)
        .is_some()
    {
        let normalized = normalize_additional_param_object(schema, value.as_object());
        return (!normalized.is_empty()).then_some(Value::Object(normalized));
    }

    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.iter().any(|option| option == value)
    {
        return None;
    }

    match schema.get("type").and_then(Value::as_str) {
        Some("string") if !value.is_string() => return None,
        Some("boolean") if !value.is_boolean() => return None,
        Some("number") if !value.is_number() => return None,
        Some("integer") if value.as_i64().is_none() && value.as_u64().is_none() => return None,
        Some("object") => return None,
        Some(_) | None => {}
    }

    let Some(number) = value.as_f64() else {
        return Some(value.clone());
    };
    if schema
        .get("minimum")
        .and_then(Value::as_f64)
        .is_some_and(|minimum| number < minimum)
        || schema
            .get("maximum")
            .and_then(Value::as_f64)
            .is_some_and(|maximum| number > maximum)
    {
        return None;
    }
    Some(value.clone())
}

fn merge_json_objects(target: &mut Map<String, Value>, overrides: Option<&Map<String, Value>>) {
    let Some(overrides) = overrides else {
        return;
    };
    for (key, value) in overrides {
        match (target.get_mut(key), value) {
            (Some(Value::Object(existing)), Value::Object(incoming)) => {
                merge_json_objects(existing, Some(incoming));
            }
            _ => {
                target.insert(key.clone(), value.clone());
            }
        }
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

    #[test]
    fn additional_params_merge_recursively_with_session_overrides() {
        let merged = merge_additional_params(
            &serde_json::json!({
                "reasoning": { "effort": "medium", "summary": "concise" },
                "parallel_tool_calls": true,
            }),
            &serde_json::json!({
                "reasoning": { "effort": "high" },
            }),
        );

        assert_eq!(merged["reasoning"]["effort"], "high");
        assert_eq!(merged["reasoning"]["summary"], "concise");
        assert_eq!(merged["parallel_tool_calls"], true);
    }

    #[test]
    fn additional_params_normalization_follows_schema_recursively() {
        let normalized = normalize_additional_params(
            &serde_json::json!({
                "type": "object",
                "properties": {
                    "reasoning": {
                        "type": "object",
                        "properties": {
                            "effort": {
                                "type": "string",
                                "enum": ["low", "high"]
                            }
                        }
                    },
                    "temperature": {
                        "type": "number",
                        "minimum": 0.0,
                        "maximum": 1.0
                    },
                    "parallel": { "type": "boolean" }
                }
            }),
            &serde_json::json!({
                "reasoning": { "effort": "high", "summary": "drop" },
                "temperature": 1.5,
                "parallel": true,
                "unsupported": "drop"
            }),
        );

        assert_eq!(
            normalized,
            serde_json::json!({
                "reasoning": { "effort": "high" },
                "parallel": true,
            })
        );
    }
}
