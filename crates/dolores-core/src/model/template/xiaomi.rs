use super::utils::model_template;
use super::{
    ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_INPUT,
    TEXT_IMAGE_VIDEO_AUDIO_INPUT, TEXT_ONLY_INPUT,
};
use crate::model::ModelModality;

pub struct XiaoMi;

impl Provider for XiaoMi {
    const ID: &'static str = "xiaomi";
    const NAME: &'static str = "Xiaomi MiMo";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[
        ProviderBaseUrlTemplate {
            id: "xiaomi_api",
            label: "MiMo API",
            base_url: "https://api.xiaomimimo.com/v1",
        },
        ProviderBaseUrlTemplate {
            id: "token_plan_cn",
            label: "MiMo TokenPlan",
            base_url: "https://token-plan-cn.xiaomimimo.com/v1",
        },
    ];

    // Official model limits: https://mimo.mi.com/docs/quick-start/model
    const MODELS: &[ModelTemplate] = &[
        mimo_model_template(
            "MiMo V2.6 Pro",
            "mimo-v2.6-pro",
            TEXT_IMAGE_VIDEO_AUDIO_INPUT,
            131_072,
        ),
        mimo_model_template(
            "MiMo V2.6 Flash",
            "mimo-v2.6-flash",
            TEXT_IMAGE_VIDEO_AUDIO_INPUT,
            131_072,
        ),
        mimo_model_template(
            "MiMo V2.6 Pro UltraSpeed",
            "mimo-v2.6-pro-ultraspeed",
            TEXT_IMAGE_VIDEO_AUDIO_INPUT,
            131_072,
        ),
        // Keep the existing templates while V2.5 is still available.
        mimo_model_template("mimo-v2.5-pro", "mimo-v2.5-pro", TEXT_ONLY_INPUT, 32_768),
        mimo_model_template("mimo-v2.5", "mimo-v2.5", TEXT_IMAGE_INPUT, 32_768),
    ];
}

// Chat Completions supports an on/off switch, rather than reasoning effort levels.
// https://mimo.mi.com/docs/en-US/quick-start/usage-guide/other/deep-thinking
const MIMO_THINKING_SCHEMA: &str = r#"{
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

const fn mimo_model_template(
    name: &'static str,
    api_model: &'static str,
    input_modalities: &'static [ModelModality],
    max_completion_tokens: usize,
) -> ModelTemplate {
    let mut template = model_template(
        api_model,
        input_modalities,
        1_048_576,
        max_completion_tokens,
    );
    template.name = name;
    template.additional_params_schema = MIMO_THINKING_SCHEMA;
    template
}
