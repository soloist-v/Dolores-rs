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
        model_template("GLM-5.2", TEXT_ONLY_INPUT, 1_000_000, 131_072),
        model_template("GLM-5.1", TEXT_ONLY_INPUT, 200_000, 128_000),
        model_template("GLM-5", TEXT_ONLY_INPUT, 200_000, 128_000),
        model_template("GLM-5-Turbo", TEXT_ONLY_INPUT, 200_000, 128_000),
        model_template("GLM-4.7", TEXT_ONLY_INPUT, 200_000, 128_000),
        model_template("GLM-5V-Turbo", TEXT_IMAGE_VIDEO_INPUT, 200_000, 128_000),
        model_template("GLM-4.6V", TEXT_IMAGE_VIDEO_INPUT, 128_000, 32_000),
        model_template("GLM-4-Long", TEXT_ONLY_INPUT, 1_000_000, 4_000),
    ];
}
