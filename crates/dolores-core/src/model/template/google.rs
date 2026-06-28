use super::utils::model_template;
use super::{ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_VIDEO_AUDIO_INPUT};

pub struct Google;

impl Provider for Google {
    const ID: &'static str = "google_gemini";
    const NAME: &'static str = "Google Gemini";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "openai_compatible",
        label: "Google Gemini OpenAI-compatible API",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai/",
    }];

    const MODELS: &[ModelTemplate] = &[
        model_template(
            "gemini-3.1-pro-preview",
            TEXT_IMAGE_VIDEO_AUDIO_INPUT,
            1_048_576,
            65_536,
        ),
        model_template(
            "gemini-3.5-flash",
            TEXT_IMAGE_VIDEO_AUDIO_INPUT,
            1_048_576,
            65_536,
        ),
        model_template(
            "gemini-3-flash-preview",
            TEXT_IMAGE_VIDEO_AUDIO_INPUT,
            1_048_576,
            65_536,
        ),
        model_template(
            "gemini-3.1-flash-lite",
            TEXT_IMAGE_VIDEO_AUDIO_INPUT,
            1_048_576,
            65_536,
        ),
    ];
}
