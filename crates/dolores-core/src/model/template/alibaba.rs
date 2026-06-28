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
        model_template("qwen3.7-plus", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 1024),
        model_template("qwen3.7-max", TEXT_ONLY_INPUT, 1_000_000, 1024),
        model_template("qwen3.6-plus", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 1024),
        model_template("qwen3.6-flash", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 1024),
        model_template("qwen3.5-plus", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 1024),
        model_template("qwen3-vl-plus", TEXT_IMAGE_VIDEO_INPUT, 262_144, 1024),
    ];
}
