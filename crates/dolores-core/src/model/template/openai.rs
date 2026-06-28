use super::utils::model_template;
use super::{ModelTemplate, Provider, ProviderBaseUrlTemplate, TEXT_IMAGE_INPUT};

pub struct OpenAI;

impl Provider for OpenAI {
    const ID: &'static str = "openai";
    const NAME: &'static str = "OpenAI";
    const BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
        id: "official",
        label: "OpenAI API",
        base_url: "https://api.openai.com/v1",
    }];

    const MODELS: &[ModelTemplate] = &[
        model_template("gpt-5.5", TEXT_IMAGE_INPUT, 1_000_000, 131_072),
        model_template("gpt-5.4", TEXT_IMAGE_INPUT, 1_000_000, 131_072),
        model_template("gpt-5.4-mini", TEXT_IMAGE_INPUT, 400_000, 131_072),
    ];
}
