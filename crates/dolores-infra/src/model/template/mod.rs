mod aggregation;
mod alibaba;
mod anthropic;
mod deepseek;
mod google;
mod moonshot;
mod nvidia;
mod openai;
mod utils;
mod xiaomi;
mod zhipu;

use crate::model::{ApiProtocol, ModelModalities, ModelModality};
pub use aggregation::BUILTIN_PROVIDER_TEMPLATES;

pub trait Provider {
    const ID: &'static str;
    const NAME: &'static str;
    const ICON: ProviderIconResource = ProviderIconResource::EMPTY;
    const BASE_URLS: &[ProviderBaseUrlTemplate];
    const MODELS: &[ModelTemplate];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: ProviderIconResource,
    pub base_urls: &'static [ProviderBaseUrlTemplate],
    pub models: &'static [ModelTemplate],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderIconResource {
    pub data: &'static [u8],
    pub media_type: &'static str,
}

impl ProviderIconResource {
    pub const EMPTY: Self = Self {
        data: &[],
        media_type: "",
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderBaseUrlTemplate {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelTemplate {
    pub name: &'static str,
    pub api_model: &'static str,
    pub api_protocol: ApiProtocol,
    pub input_modalities: &'static [ModelModality],
    pub output_modalities: &'static [ModelModality],
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    /// Maximum number of tool calls executed concurrently. Values up to one
    /// disable parallel tool execution and provider parallel-call hints.
    pub max_parallel_tool_calls: usize,
    pub additional_params_schema: &'static str,
    pub default_additional_params: &'static str,
}

impl ModelTemplate {
    pub fn modalities(self) -> ModelModalities {
        ModelModalities {
            input: self.input_modalities.to_vec(),
            output: self.output_modalities.to_vec(),
        }
    }
}

const TEXT_ONLY_INPUT: &[ModelModality] = &[ModelModality::Text];
const TEXT_IMAGE_INPUT: &[ModelModality] = &[ModelModality::Text, ModelModality::Image];
const TEXT_IMAGE_VIDEO_INPUT: &[ModelModality] = &[
    ModelModality::Text,
    ModelModality::Image,
    ModelModality::Video,
];
const TEXT_IMAGE_VIDEO_AUDIO_INPUT: &[ModelModality] = &[
    ModelModality::Text,
    ModelModality::Image,
    ModelModality::Video,
    ModelModality::Audio,
];
const TEXT_ONLY_OUTPUT: &[ModelModality] = &[ModelModality::Text];

pub const EMPTY_ADDITIONAL_PARAMS: &str = "{}";
pub const DEFAULT_MAX_PARALLEL_TOOL_CALLS: usize = 16;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::normalize_additional_params;
    use serde_json::{Value, json};
    use std::collections::HashSet;

    fn provider(id: &str) -> &'static ProviderTemplate {
        BUILTIN_PROVIDER_TEMPLATES
            .iter()
            .find(|provider| provider.id == id)
            .unwrap_or_else(|| panic!("provider template {id} should exist"))
    }

    fn model(provider_id: &str, api_model: &str) -> &'static ModelTemplate {
        provider(provider_id)
            .models
            .iter()
            .find(|model| model.api_model == api_model)
            .unwrap_or_else(|| panic!("model template {provider_id}/{api_model} should exist"))
    }

    fn schema(provider_id: &str, api_model: &str) -> Value {
        serde_json::from_str(model(provider_id, api_model).additional_params_schema)
            .expect("additional parameter schema should be valid JSON")
    }

    #[test]
    fn template_json_is_valid_and_model_ids_are_unique_per_provider() {
        for provider in BUILTIN_PROVIDER_TEMPLATES {
            let mut model_ids = HashSet::new();
            for model in provider.models {
                assert!(
                    model_ids.insert(model.api_model),
                    "duplicate model template {}/{}",
                    provider.id,
                    model.api_model
                );
                assert!(
                    serde_json::from_str::<Value>(model.additional_params_schema)
                        .is_ok_and(|value| value.is_object()),
                    "invalid additional parameter schema for {}/{}",
                    provider.id,
                    model.api_model
                );
                assert!(
                    serde_json::from_str::<Value>(model.default_additional_params)
                        .is_ok_and(|value| value.is_object()),
                    "invalid default additional parameters for {}/{}",
                    provider.id,
                    model.api_model
                );
            }
        }
    }

    #[test]
    fn openai_effort_options_follow_the_template_contract() {
        for model in provider("openai").models {
            let schema: Value = serde_json::from_str(model.additional_params_schema).unwrap();
            let efforts = schema["properties"]["reasoning"]["properties"]["effort"]["enum"]
                .as_array()
                .expect("OpenAI reasoning effort should have an enum");
            for effort in efforts {
                assert!(
                    effort.as_str().is_some_and(|value| matches!(
                        value,
                        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
                    )),
                    "Rig does not accept effort {effort} for {}",
                    model.api_model
                );
            }
        }

        let gpt_5_6 = schema("openai", "gpt-5.6-sol");
        let efforts = gpt_5_6["properties"]["reasoning"]["properties"]["effort"]["enum"]
            .as_array()
            .unwrap();
        assert!(!efforts.contains(&json!("minimal")));
        assert!(!efforts.contains(&json!("ultra")));
        assert!(efforts.contains(&json!("max")));
    }

    #[test]
    fn responses_templates_only_advertise_the_enabled_transport_modalities() {
        for provider in BUILTIN_PROVIDER_TEMPLATES {
            for model in provider
                .models
                .iter()
                .filter(|model| model.api_protocol == ApiProtocol::OpenAiResponses)
            {
                assert!(
                    model
                        .input_modalities
                        .iter()
                        .all(|value| matches!(value, ModelModality::Text | ModelModality::Image)),
                    "{}/{}",
                    provider.id,
                    model.api_model
                );
            }
        }
        assert!(
            model("xiaomi", "mimo-v2.6-pro")
                .input_modalities
                .contains(&ModelModality::Image)
        );
        assert!(
            model("qwen", "qwen3.7-plus")
                .input_modalities
                .contains(&ModelModality::Image)
        );
        assert_eq!(
            provider("zhipu_glm").base_urls[0].base_url,
            "https://open.bigmodel.cn/api/v1"
        );
        assert!(
            provider("zhipu_glm_chat")
                .base_urls
                .iter()
                .any(|url| url.id == "coding_plan")
        );
    }

    #[test]
    fn provider_specific_reasoning_params_survive_normalization() {
        let qwen = normalize_additional_params(
            &schema("qwen", "qwen3.7-plus"),
            &json!({
                "enable_thinking": true,
                "reasoning": { "effort": "high" }
            }),
        );
        assert_eq!(qwen, json!({ "reasoning": { "effort": "high" } }));

        let deepseek = normalize_additional_params(
            &schema("deepseek", "deepseek-v4-pro"),
            &json!({
                "thinking": { "type": "enabled" },
                "reasoning_effort": "max",
                "reasoning": { "effort": "high" }
            }),
        );
        assert_eq!(deepseek, json!({ "reasoning": { "effort": "high" } }));

        let anthropic = normalize_additional_params(
            &schema("anthropic", "claude-opus-4-6"),
            &json!({
                "thinking": { "type": "adaptive" },
                "output_config": { "effort": "max" },
                "reasoning": { "effort": "high" }
            }),
        );
        assert_eq!(
            anthropic,
            json!({
                "thinking": { "type": "adaptive" },
                "output_config": { "effort": "max" }
            })
        );
    }
}
