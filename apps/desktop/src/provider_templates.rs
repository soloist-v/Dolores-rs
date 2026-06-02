use dolores_core::model::{ModelModalities, ModelModality};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub base_urls: &'static [ProviderBaseUrlTemplate],
    pub models: &'static [ModelTemplate],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderBaseUrlTemplate {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelTemplate {
    pub name: &'static str,
    pub api_model: &'static str,
    pub input_modalities: &'static [ModelModality],
    pub output_modalities: &'static [ModelModality],
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    pub parallel_tool_calls: bool,
}

impl ModelTemplate {
    pub fn modalities(self) -> ModelModalities {
        ModelModalities {
            input: self.input_modalities.to_vec(),
            output: self.output_modalities.to_vec(),
        }
    }
}

pub fn builtin_provider_templates() -> &'static [ProviderTemplate] {
    &BUILTIN_PROVIDER_TEMPLATES
}

pub fn provider_template(id: &str) -> Option<&'static ProviderTemplate> {
    builtin_provider_templates()
        .iter()
        .find(|template| template.id == id)
}

pub fn provider_base_url_template(
    provider_id: &str,
    base_url_id: &str,
) -> Option<&'static ProviderBaseUrlTemplate> {
    provider_template(provider_id)?
        .base_urls
        .iter()
        .find(|base_url| base_url.id == base_url_id)
}

const TEXT_ONLY_INPUT: &[ModelModality] = &[ModelModality::Text];
const TEXT_IMAGE_INPUT: &[ModelModality] = &[ModelModality::Text, ModelModality::Image];
const TEXT_ONLY_OUTPUT: &[ModelModality] = &[ModelModality::Text];

const MIMO_BASE_URLS: &[ProviderBaseUrlTemplate] = &[
    ProviderBaseUrlTemplate {
        id: "xiaomi_api",
        label: "XiaoMi API",
        base_url: "https://api.xiaomimimo.com/v1",
    },
    ProviderBaseUrlTemplate {
        id: "token_plan_cn",
        label: "XiaoMi TokenPlan",
        base_url: "https://token-plan-cn.xiaomimimo.com/v1",
    },
];

const MIMO_MODELS: &[ModelTemplate] = &[
    ModelTemplate {
        name: "mimo-v2.5-pro",
        api_model: "mimo-v2.5-pro",
        input_modalities: TEXT_ONLY_INPUT,
        output_modalities: TEXT_ONLY_OUTPUT,
        max_retries: 20,
        max_context_tokens: 1_048_576,
        max_completion_tokens: 1024,
        parallel_tool_calls: true,
    },
    ModelTemplate {
        name: "mimo-v2.5",
        api_model: "mimo-v2.5",
        input_modalities: TEXT_IMAGE_INPUT,
        output_modalities: TEXT_ONLY_OUTPUT,
        max_retries: 20,
        max_context_tokens: 1_048_576,
        max_completion_tokens: 1024,
        parallel_tool_calls: true,
    },
];

const DEEPSEEK_BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
    id: "official",
    label: "DeepSeek API",
    base_url: "https://api.deepseek.com",
}];

const DEEPSEEK_MODELS: &[ModelTemplate] = &[
    ModelTemplate {
        name: "DeepSeek V4 Pro",
        api_model: "deepseek-v4-pro",
        input_modalities: TEXT_ONLY_INPUT,
        output_modalities: TEXT_ONLY_OUTPUT,
        max_retries: 20,
        max_context_tokens: 1_048_576,
        max_completion_tokens: 393_216,
        parallel_tool_calls: true,
    },
    ModelTemplate {
        name: "DeepSeek V4 Flash",
        api_model: "deepseek-v4-flash",
        input_modalities: TEXT_ONLY_INPUT,
        output_modalities: TEXT_ONLY_OUTPUT,
        max_retries: 20,
        max_context_tokens: 1_048_576,
        max_completion_tokens: 393_216,
        parallel_tool_calls: true,
    },
];

const BUILTIN_PROVIDER_TEMPLATES: [ProviderTemplate; 2] = [
    ProviderTemplate {
        id: "xiaomi",
        name: "XiaoMi",
        base_urls: MIMO_BASE_URLS,
        models: MIMO_MODELS,
    },
    ProviderTemplate {
        id: "deepseek",
        name: "DeepSeek",
        base_urls: DEEPSEEK_BASE_URLS,
        models: DEEPSEEK_MODELS,
    },
];
