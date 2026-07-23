use super::{ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_ONLY_INPUT, TEXT_ONLY_OUTPUT};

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
            input_modalities: TEXT_ONLY_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_048_576,
            max_completion_tokens: 1024,
            parallel_tool_calls: true,
            reasoning_effort: &[
                "none",
                "minimal",
                "low",
                "medium",
                "high",
                "xhigh",
            ],
        },
        ModelTemplate {
            name: "DeepSeek V4 Flash",
            api_model: "deepseek-v4-flash",
            input_modalities: TEXT_ONLY_INPUT,
            output_modalities: TEXT_ONLY_OUTPUT,
            max_retries: 20,
            max_context_tokens: 1_048_576,
            max_completion_tokens: 1024,
            parallel_tool_calls: true,
            reasoning_effort: &[
                "none",
                "minimal",
                "low",
                "medium",
                "high",
                "xhigh",
            ],
        },
    ];
}
