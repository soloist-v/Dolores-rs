use super::utils::model_template;
use super::{ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_INPUT, TEXT_ONLY_OUTPUT};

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
            name: "gpt-5.6",
            api_model: "gpt-5.6",
            input_modalities: TEXT_IMAGE_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_000_000,
            max_completion_tokens: 131_072,
            parallel_tool_calls: true,
            reasoning_effort: &[
                "none",
                "minimal",
                "low",
                "medium",
                "high",
                "xhigh",
                "ultra",
            ],
        },
        ModelTemplate {
            name: "gpt-5.5",
            api_model: "gpt-5.5",
            input_modalities: TEXT_IMAGE_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_000_000,
            max_completion_tokens: 131_072,
            parallel_tool_calls: true,
            reasoning_effort: &[
                "none",
                "minimal",
                "low",
                "medium",
                "high",
                "xhigh",
                "ultra",
            ],
        },
        model_template("gpt-5.5", TEXT_IMAGE_INPUT, 1_000_000, 131_072),
        model_template("gpt-5.4", TEXT_IMAGE_INPUT, 1_000_000, 131_072),
        model_template("gpt-5.4-mini", TEXT_IMAGE_INPUT, 400_000, 131_072),
    ];
}
