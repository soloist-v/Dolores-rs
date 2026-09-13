use super::utils::model_template;
use super::{
    EMPTY_ADDITIONAL_PARAMS, ModelTemplate, Provider, ProviderBaseUrlTemplate,
    TEXT_IMAGE_VIDEO_INPUT, TEXT_ONLY_INPUT,
};
use crate::model::ApiProtocol;

pub struct Moonshot;

impl Provider for Moonshot {
    const ID: &'static str = "kimi";
    const NAME: &'static str = "Kimi / Moonshot AI";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "official",
        label: "Moonshot AI API",
        base_url: "https://api.moonshot.cn/v1",
    }];

    const MODELS: &[ModelTemplate] = &[
        kimi_k3_model_template("kimi-k3", TEXT_IMAGE_VIDEO_INPUT, 1_048_576, 131_072),
        kimi_model_template("kimi-k2.7-code", TEXT_IMAGE_VIDEO_INPUT, 262_144, 32_768),
        kimi_model_template(
            "kimi-k2.7-code-highspeed",
            TEXT_IMAGE_VIDEO_INPUT,
            262_144,
            32_768,
        ),
        kimi_model_template("kimi-k2.6", TEXT_IMAGE_VIDEO_INPUT, 262_144, 32_768),
        model_template("kimi-k2.5", TEXT_IMAGE_VIDEO_INPUT, 262_144, 32_768),
        model_template("kimi-k2-thinking", TEXT_ONLY_INPUT, 262_144, 32_768),
        model_template("moonshot-v1", TEXT_ONLY_INPUT, 131_072, 32_768),
    ];
}

const KIMI_K3_REASONING_EFFORT_SCHEMA: &str = r#"{
    "type": "object",
    "properties": {
        "reasoning_effort": {
            "type": "string",
            "enum": ["low", "high", "max"],
            "x-ui": { "component": "segmented", "label": "reasoning effort", "order": 10 }
        }
    }
}"#;

const KIMI_THINKING_SCHEMA: &str = r#"{
    "type": "object",
    "properties": {
        "thinking": {
            "type": "object",
            "properties": {
                "type": {
                    "type": "string",
                    "enum": ["enabled", "disabled"],
                    "x-ui": { "component": "segmented", "label": "thinking", "order": 10 }
                }
            }
        }
    }
}"#;

const fn kimi_k3_model_template(
    api_model: &'static str,
    input_modalities: &'static [crate::model::ModelModality],
    max_context_tokens: usize,
    max_completion_tokens: usize,
) -> ModelTemplate {
    let mut template = model_template(
        api_model,
        input_modalities,
        max_context_tokens,
        max_completion_tokens,
    );
    template.api_protocol = ApiProtocol::OpenAiChatCompletions;
    template.additional_params_schema = KIMI_K3_REASONING_EFFORT_SCHEMA;
    template.default_additional_params = EMPTY_ADDITIONAL_PARAMS;
    template
}

const fn kimi_model_template(
    api_model: &'static str,
    input_modalities: &'static [crate::model::ModelModality],
    max_context_tokens: usize,
    max_completion_tokens: usize,
) -> ModelTemplate {
    let mut template = model_template(
        api_model,
        input_modalities,
        max_context_tokens,
        max_completion_tokens,
    );
    template.additional_params_schema = KIMI_THINKING_SCHEMA;
    template
}
