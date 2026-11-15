use super::utils::model_template;
use super::{
    ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_VIDEO_INPUT, TEXT_ONLY_INPUT,
};

pub struct Alibaba;

impl Provider for Alibaba {
    const ID: &'static str = "qwen";
    const NAME: &'static str = "Qwen / Alibaba Cloud Model Studio";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "model_studio",
        label: "Alibaba Cloud Model Studio",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    }];

    const MODELS: &[ModelTemplate] = &[
        qwen_model_template("qwen3.8-max", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 32_768),
        qwen_model_template("qwen3.8-flash", TEXT_ONLY_INPUT, 1_000_000, 32_768),
        qwen_model_template("qwen3.7-plus", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 32_768),
        qwen_model_template("qwen3.7-max", TEXT_ONLY_INPUT, 1_000_000, 32_768),
        qwen_model_template("qwen3.7-flash", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 32_768),
        qwen_model_template("qwen3.6-plus", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 32_768),
        qwen_model_template("qwen3.6-flash", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 32_768),
        qwen_model_template("qwen3.5-plus", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 32_768),
        qwen_chat_model_template("qwen3-vl-plus", TEXT_IMAGE_VIDEO_INPUT, 262_144, 32_768),
    ];
}

const QWEN_THINKING_SCHEMA: &str = r#"{
    "type": "object",
    "properties": {
        "enable_thinking": {
            "type": "boolean",
            "x-ui": { "component": "switch", "label": "thinking", "order": 10 }
        }
    }
}"#;

const fn qwen_chat_model_template(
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
    template.additional_params_schema = QWEN_THINKING_SCHEMA;
    template
}

// https://help.aliyun.com/zh/model-studio/qwen-api-via-openai-responses
const fn qwen_model_template(
    api_model: &'static str,
    modalities: &'static [crate::model::ModelModality],
    context: usize,
    output: usize,
) -> ModelTemplate {
    let mut model = qwen_chat_model_template(api_model, modalities, context, output);
    model.api_protocol = crate::model::ApiProtocol::OpenAiResponses;
    model.input_modalities = super::utils::responses_input_modalities(modalities);
    model.additional_params_schema = super::utils::RESPONSES_REASONING_STANDARD;
    model
}
