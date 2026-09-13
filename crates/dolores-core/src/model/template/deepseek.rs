use super::{
    DEFAULT_MAX_PARALLEL_TOOL_CALLS, EMPTY_ADDITIONAL_PARAMS, ModelTemplate, Provider,
    ProviderBaseUrlTemplate, TEXT_ONLY_INPUT, TEXT_ONLY_OUTPUT,
};
use crate::model::ApiProtocol;

pub struct DeepSeek;

impl Provider for DeepSeek {
    const ID: &'static str = "deepseek";
    const NAME: &'static str = "DeepSeek";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "official",
        label: "DeepSeek API",
        base_url: "https://api.deepseek.com",
    }];

    const MODELS: &[ModelTemplate] = &[
        ModelTemplate {
            name: "DeepSeek V4 Pro",
            api_model: "deepseek-v4-pro",
            api_protocol: ApiProtocol::OpenAiChatCompletions,
            input_modalities: TEXT_ONLY_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_048_576,
            max_completion_tokens: 32_768,
            max_parallel_tool_calls: DEFAULT_MAX_PARALLEL_TOOL_CALLS,
            additional_params_schema: DEEPSEEK_REASONING_SCHEMA,
            default_additional_params: EMPTY_ADDITIONAL_PARAMS,
        },
        ModelTemplate {
            name: "DeepSeek V4 Flash",
            api_model: "deepseek-v4-flash",
            api_protocol: ApiProtocol::OpenAiChatCompletions,
            input_modalities: TEXT_ONLY_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_048_576,
            max_completion_tokens: 32_768,
            max_parallel_tool_calls: DEFAULT_MAX_PARALLEL_TOOL_CALLS,
            additional_params_schema: DEEPSEEK_REASONING_SCHEMA,
            default_additional_params: EMPTY_ADDITIONAL_PARAMS,
        },
    ];
}

const DEEPSEEK_REASONING_SCHEMA: &str = r#"{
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
        },
        "reasoning_effort": {
            "type": "string",
            "enum": ["low", "high", "max"],
            "x-ui": { "component": "segmented", "label": "reasoning effort", "order": 20 }
        }
    }
}"#;
