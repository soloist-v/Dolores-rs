use super::utils::model_template;
use super::{
    ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_VIDEO_AUDIO_INPUT, TEXT_ONLY_INPUT,
};

pub struct NVIDIA;

impl Provider for NVIDIA {
    const ID: &'static str = "nvidia_nim";
    const NAME: &'static str = "NVIDIA Nemotron / NVIDIA NIM";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "official",
        label: "NVIDIA NIM API",
        base_url: "https://integrate.api.nvidia.com/v1",
    }];

    const MODELS: &[ModelTemplate] = &[
        model_template(
            "nemotron-3-nano-30b-a3b-reasoning",
            TEXT_ONLY_INPUT,
            1_000_000,
            32_768,
        ),
        model_template("nemotron-3-super", TEXT_ONLY_INPUT, 1_000_000, 32_768),
        model_template("nemotron-3-ultra", TEXT_ONLY_INPUT, 1_000_000, 32_768),
        model_template(
            "nemotron-3-nano-omni-30b-a3b-reasoning",
            TEXT_IMAGE_VIDEO_AUDIO_INPUT,
            1_000_000,
            32_768,
        ),
    ];
}
