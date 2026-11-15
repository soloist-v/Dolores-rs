use super::utils::model_template;
use super::{ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_INPUT, TEXT_ONLY_INPUT};
use crate::model::{ApiProtocol, ModelModality};

pub struct DeepSeek;

impl Provider for DeepSeek {
    const ID: &'static str = "deepseek";
    const NAME: &'static str = "DeepSeek";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "official",
        label: "DeepSeek API",
        base_url: "https://api.deepseek.com",
    }];

    // Official model metadata: https://api-docs.deepseek.com/api/list-models/
    const MODELS: &[ModelTemplate] = &[
        deepseek_responses_template("DeepSeek V4.1 Flash", "deepseek-flash", TEXT_IMAGE_INPUT),
        deepseek_responses_template("DeepSeek V4 Pro", "deepseek-v4-pro", TEXT_ONLY_INPUT),
        // The old Flash ID currently routes to V4.1 Flash.
        deepseek_model_template(
            "DeepSeek V4 Flash (Legacy alias)",
            "deepseek-v4-flash",
            TEXT_IMAGE_INPUT,
        ),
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

const fn deepseek_model_template(
    name: &'static str,
    api_model: &'static str,
    input_modalities: &'static [ModelModality],
) -> ModelTemplate {
    let mut template = model_template(api_model, input_modalities, 1_048_576, 393_216);
    template.name = name;
    template.additional_params_schema = DEEPSEEK_REASONING_SCHEMA;
    template
}

// https://api-docs.deepseek.com/api/create-response/
const fn deepseek_responses_template(
    name: &'static str,
    api_model: &'static str,
    modalities: &'static [ModelModality],
) -> ModelTemplate {
    let mut model = deepseek_model_template(name, api_model, modalities);
    model.api_protocol = ApiProtocol::OpenAiResponses;
    model.input_modalities = super::utils::responses_input_modalities(modalities);
    model.additional_params_schema = super::utils::RESPONSES_REASONING_DEEPSEEK;
    model
}
