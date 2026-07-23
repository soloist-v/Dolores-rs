mod aggregation;
mod alibaba;
mod deepseek;
mod google;
mod moonshot;
mod nvidia;
mod openai;
mod utils;
mod xiaomi;
mod zhipu;

use crate::model::{ModelModalities, ModelModality};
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
    pub input_modalities: &'static [ModelModality],
    pub output_modalities: &'static [ModelModality],
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    pub parallel_tool_calls: bool,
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
pub const REASONING_EFFORT_SCHEMA: &str = r#"{
    "type": "object",
    "properties": {
        "reasoning": {
            "type": "object",
            "properties": {
                "effort": {
                    "type": "string",
                    "enum": ["none", "minimal", "low", "medium", "high", "xhigh", "ultra"],
                    "x-ui": { "component": "segmented", "label": "reasoning effort", "order": 10 }
                }
            }
        }
    }
}"#;
