use super::utils::model_template;
use super::{
    ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_VIDEO_INPUT, TEXT_ONLY_INPUT,
};

pub struct Moonshot;

impl Provider for Moonshot {
    const ID: &'static str = "kimi";
    const NAME: &'static str = "Kimi / Moonshot AI";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "official",
        label: "Moonshot AI API",
        base_url: "https://api.moonshot.cn/v1",
    }];

    const MODELS: &[ModelTemplate] = &[
        model_template("kimi-k2.6", TEXT_IMAGE_VIDEO_INPUT, 262_144, 32_768),
        model_template("kimi-k2.5", TEXT_IMAGE_VIDEO_INPUT, 262_144, 32_768),
        model_template("kimi-k2-thinking", TEXT_ONLY_INPUT, 262_144, 32_768),
        model_template("moonshot-v1", TEXT_ONLY_INPUT, 131_072, 1024),
    ];
}
