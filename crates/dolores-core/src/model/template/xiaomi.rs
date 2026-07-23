use super::{
    ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_INPUT, TEXT_ONLY_INPUT,
    TEXT_ONLY_OUTPUT,
};

pub struct XiaoMi;

impl Provider for XiaoMi {
    const ID: &'static str = "xiaomi";
    const NAME: &'static str = "XiaoMi";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[
        ProviderBaseUrlTemplate {
            id: "xiaomi_api",
            label: "XiaoMi API",
            base_url: "https://api.xiaomimimo.com/v1",
        },
        ProviderBaseUrlTemplate {
            id: "token_plan_cn",
            label: "XiaoMi TokenPlan",
            base_url: "https://token-plan-cn.xiaomimimo.com/v1",
        },
    ];

    const MODELS: &[ModelTemplate] = &[
        ModelTemplate {
            name: "mimo-v2.5-pro",
            api_model: "mimo-v2.5-pro",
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
            name: "mimo-v2.5",
            api_model: "mimo-v2.5",
            input_modalities: TEXT_IMAGE_INPUT,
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
