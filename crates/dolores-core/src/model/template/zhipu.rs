use super::utils::model_template;
use super::{
    ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_VIDEO_INPUT, TEXT_ONLY_INPUT,
};

pub struct Zhipu;

impl Provider for Zhipu {
    const ID: &'static str = "zhipu_glm";
    const NAME: &'static str = "Zhipu / GLM";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[
        ProviderBaseUrlTemplate {
            id: "official",
            label: "Zhipu GLM API",
            base_url: "https://open.bigmodel.cn/api/paas/v4",
        },
        ProviderBaseUrlTemplate {
            id: "coding_plan",
            label: "Zhipu GLM Coding Plan",
            base_url: "https://open.bigmodel.cn/api/coding/paas/v4",
        },
    ];

    const MODELS: &[ModelTemplate] = &[
        glm_model_template("GLM-5.2", TEXT_ONLY_INPUT, 1_000_000, 131_072),
        glm_model_template("GLM-5.1", TEXT_ONLY_INPUT, 200_000, 128_000),
        glm_model_template("GLM-5", TEXT_ONLY_INPUT, 200_000, 128_000),
        glm_model_template("GLM-5-Turbo", TEXT_ONLY_INPUT, 200_000, 128_000),
        glm_model_template("GLM-4.7", TEXT_ONLY_INPUT, 200_000, 128_000),
        glm_model_template("GLM-5V-Turbo", TEXT_IMAGE_VIDEO_INPUT, 200_000, 128_000),
        glm_model_template("GLM-4.6V", TEXT_IMAGE_VIDEO_INPUT, 128_000, 32_000),
        model_template("GLM-4-Long", TEXT_ONLY_INPUT, 1_000_000, 4_000),
    ];
}

const GLM_THINKING_SCHEMA: &str = r#"{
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

const fn glm_model_template(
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
    template.additional_params_schema = GLM_THINKING_SCHEMA;
    template
}
