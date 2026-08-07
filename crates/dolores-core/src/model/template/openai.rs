use super::utils::responses_model_template;
use super::{
    DEFAULT_MAX_PARALLEL_TOOL_CALLS, EMPTY_ADDITIONAL_PARAMS, ModelTemplate, Provider,
    ProviderBaseUrlTemplate, TEXT_IMAGE_INPUT, TEXT_ONLY_OUTPUT,
};
use crate::model::ApiProtocol;

pub struct OpenAI;

impl Provider for OpenAI {
    const ID: &'static str = "openai";
    const NAME: &'static str = "OpenAI";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "official",
        label: "OpenAI API",
        base_url: "https://api.openai.com/v1",
    }];

    const MODELS: &[ModelTemplate] = &[
        ModelTemplate {
            name: "gpt-5.6-sol",
            api_model: "gpt-5.6-sol",
            api_protocol: ApiProtocol::OpenAiResponses,
            input_modalities: TEXT_IMAGE_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_000_000,
            max_completion_tokens: 131_072,
            max_parallel_tool_calls: DEFAULT_MAX_PARALLEL_TOOL_CALLS,
            additional_params_schema: GPT_5_6_REASONING_EFFORT_SCHEMA,
            default_additional_params: EMPTY_ADDITIONAL_PARAMS,
        },
        ModelTemplate {
            name: "gpt-5.6-terra",
            api_model: "gpt-5.6-terra",
            api_protocol: ApiProtocol::OpenAiResponses,
            input_modalities: TEXT_IMAGE_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_000_000,
            max_completion_tokens: 131_072,
            max_parallel_tool_calls: DEFAULT_MAX_PARALLEL_TOOL_CALLS,
            additional_params_schema: GPT_5_6_REASONING_EFFORT_SCHEMA,
            default_additional_params: EMPTY_ADDITIONAL_PARAMS,
        },
        ModelTemplate {
            name: "gpt-5.6-luna",
            api_model: "gpt-5.6-luna",
            api_protocol: ApiProtocol::OpenAiResponses,
            input_modalities: TEXT_IMAGE_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_000_000,
            max_completion_tokens: 131_072,
            max_parallel_tool_calls: DEFAULT_MAX_PARALLEL_TOOL_CALLS,
            additional_params_schema: GPT_5_6_REASONING_EFFORT_SCHEMA,
            default_additional_params: EMPTY_ADDITIONAL_PARAMS,
        },
        ModelTemplate {
            name: "gpt-5.5",
            api_model: "gpt-5.5",
            api_protocol: ApiProtocol::OpenAiResponses,
            input_modalities: TEXT_IMAGE_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_000_000,
            max_completion_tokens: 131_072,
            max_parallel_tool_calls: DEFAULT_MAX_PARALLEL_TOOL_CALLS,
            additional_params_schema: GPT_5_REASONING_EFFORT_SCHEMA,
            default_additional_params: EMPTY_ADDITIONAL_PARAMS,
        },
        openai_responses_model_template("gpt-5.4", TEXT_IMAGE_INPUT, 1_000_000, 131_072),
        openai_responses_model_template("gpt-5.4-mini", TEXT_IMAGE_INPUT, 400_000, 131_072),
    ];
}

macro_rules! reasoning_effort_schema {
    ($values:literal) => {
        concat!(
            r#"{
    "type": "object",
    "properties": {
        "reasoning": {
            "type": "object",
            "properties": {
                "effort": {
                    "type": "string",
                    "enum": "#,
            $values,
            r#",
                    "x-ui": { "component": "segmented", "label": "reasoning effort", "order": 10 }
                }
            }
        }
    }
}"#,
        )
    };
}

const GPT_5_REASONING_EFFORT_SCHEMA: &str =
    reasoning_effort_schema!(r#"["none", "low", "medium", "high"]"#);
const GPT_5_6_REASONING_EFFORT_SCHEMA: &str =
    reasoning_effort_schema!(r#"["none", "low", "medium", "high", "xhigh", "max"]"#);

const fn openai_responses_model_template(
    api_model: &'static str,
    input_modalities: &'static [crate::model::ModelModality],
    max_context_tokens: usize,
    max_completion_tokens: usize,
) -> ModelTemplate {
    let mut template = responses_model_template(
        api_model,
        input_modalities,
        max_context_tokens,
        max_completion_tokens,
    );
    template.additional_params_schema = GPT_5_REASONING_EFFORT_SCHEMA;
    template
}
