use super::{
    DEFAULT_MAX_PARALLEL_TOOL_CALLS, EMPTY_ADDITIONAL_PARAMS, ModelTemplate, Provider,
    ProviderBaseUrlTemplate, TEXT_IMAGE_INPUT, TEXT_ONLY_OUTPUT,
};
use crate::model::ApiProtocol;

pub struct Anthropic;

impl Provider for Anthropic {
    const ID: &'static str = "anthropic";
    const NAME: &'static str = "Anthropic";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "official",
        label: "Anthropic API",
        base_url: "https://api.anthropic.com/v1",
    }];

    const MODELS: &[ModelTemplate] = &[
        anthropic_model_template(
            "claude-opus-4-6",
            1_000_000,
            128_000,
            CLAUDE_OPUS_4_6_ADDITIONAL_PARAMS_SCHEMA,
        ),
        anthropic_model_template(
            "claude-sonnet-4-6",
            1_000_000,
            64_000,
            CLAUDE_SONNET_4_6_ADDITIONAL_PARAMS_SCHEMA,
        ),
    ];
}

const fn anthropic_model_template(
    api_model: &'static str,
    max_context_tokens: usize,
    max_completion_tokens: usize,
    additional_params_schema: &'static str,
) -> ModelTemplate {
    ModelTemplate {
        name: api_model,
        api_model,
        api_protocol: ApiProtocol::AnthropicMessages,
        input_modalities: TEXT_IMAGE_INPUT,
        output_modalities: TEXT_ONLY_OUTPUT,
        max_retries: 20,
        max_context_tokens,
        max_completion_tokens,
        max_parallel_tool_calls: DEFAULT_MAX_PARALLEL_TOOL_CALLS,
        additional_params_schema,
        default_additional_params: EMPTY_ADDITIONAL_PARAMS,
    }
}

macro_rules! anthropic_reasoning_schema {
    ($efforts:literal) => {
        concat!(
            r#"{
    "type": "object",
    "properties": {
        "thinking": {
            "type": "object",
            "properties": {
                "type": {
                    "type": "string",
                    "enum": ["adaptive", "enabled", "disabled"],
                    "x-ui": { "component": "segmented", "label": "thinking", "order": 10 }
                },
                "budget_tokens": {
                    "type": "integer",
                    "minimum": 1024,
                    "x-ui": { "component": "number", "label": "thinking budget", "order": 20 }
                }
            }
        },
        "output_config": {
            "type": "object",
            "properties": {
                "effort": {
                    "type": "string",
                    "enum": "#,
            $efforts,
            r#",
                    "x-ui": { "component": "segmented", "label": "effort", "order": 30 }
                }
            }
        }
    }
}"#,
        )
    };
}

const CLAUDE_OPUS_4_6_ADDITIONAL_PARAMS_SCHEMA: &str =
    anthropic_reasoning_schema!(r#"["low", "medium", "high", "max"]"#);
const CLAUDE_SONNET_4_6_ADDITIONAL_PARAMS_SCHEMA: &str =
    anthropic_reasoning_schema!(r#"["low", "medium", "high", "max"]"#);
