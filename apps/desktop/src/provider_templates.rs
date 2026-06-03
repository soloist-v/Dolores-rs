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
const TEXT_IMAGE_VIDEO_INPUT: &[ModelModality] = &[
    ModelModality::Text,
    ModelModality::Image,
    ModelModality::Video,
];
const TEXT_IMAGE_VIDEO_AUDIO_INPUT: &[ModelModality] = &[
    ModelModality::Text,
    ModelModality::Image,
    ModelModality::Video,
    ModelModality::Audio,
];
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
        max_completion_tokens: 1024,
        parallel_tool_calls: true,
    },
    ModelTemplate {
        name: "DeepSeek V4 Flash",
        api_model: "deepseek-v4-flash",
        input_modalities: TEXT_ONLY_INPUT,
        output_modalities: TEXT_ONLY_OUTPUT,
        max_retries: 20,
        max_context_tokens: 1_048_576,
        max_completion_tokens: 1024,
        parallel_tool_calls: true,
    },
];

const QWEN_BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
    id: "model_studio",
    label: "Alibaba Cloud Model Studio",
    base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
}];

const QWEN_MODELS: &[ModelTemplate] = &[
    model_template("qwen3.7-plus", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 1024),
    model_template("qwen3.7-max", TEXT_ONLY_INPUT, 1_000_000, 1024),
    model_template("qwen3.6-plus", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 1024),
    model_template("qwen3.6-flash", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 1024),
    model_template("qwen3.5-plus", TEXT_IMAGE_VIDEO_INPUT, 1_000_000, 1024),
    model_template("qwen3-vl-plus", TEXT_IMAGE_VIDEO_INPUT, 262_144, 1024),
];

const OPENAI_BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
    id: "official",
    label: "OpenAI API",
    base_url: "https://api.openai.com/v1",
}];

const OPENAI_MODELS: &[ModelTemplate] = &[
    model_template("gpt-5.5", TEXT_IMAGE_INPUT, 1_000_000, 131_072),
    model_template("gpt-5.4", TEXT_IMAGE_INPUT, 1_000_000, 131_072),
    model_template("gpt-5.4-mini", TEXT_IMAGE_INPUT, 400_000, 131_072),
];

const GEMINI_BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
    id: "openai_compatible",
    label: "Google Gemini OpenAI-compatible API",
    base_url: "https://generativelanguage.googleapis.com/v1beta/openai/",
}];

const GEMINI_MODELS: &[ModelTemplate] = &[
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

const GLM_BASE_URLS: &[ProviderBaseUrlTemplate] = &[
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

const GLM_MODELS: &[ModelTemplate] = &[
    model_template("GLM-5.1", TEXT_ONLY_INPUT, 200_000, 128_000),
    model_template("GLM-5", TEXT_ONLY_INPUT, 200_000, 128_000),
    model_template("GLM-5-Turbo", TEXT_ONLY_INPUT, 200_000, 128_000),
    model_template("GLM-4.7", TEXT_ONLY_INPUT, 200_000, 128_000),
    model_template("GLM-5V-Turbo", TEXT_IMAGE_VIDEO_INPUT, 200_000, 128_000),
    model_template("GLM-4.6V", TEXT_IMAGE_VIDEO_INPUT, 128_000, 32_000),
    model_template("GLM-4-Long", TEXT_ONLY_INPUT, 1_000_000, 4_000),
];

const KIMI_BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
    id: "official",
    label: "Moonshot AI API",
    base_url: "https://api.moonshot.cn/v1",
}];

const KIMI_MODELS: &[ModelTemplate] = &[
    model_template("kimi-k2.6", TEXT_IMAGE_VIDEO_INPUT, 262_144, 32_768),
    model_template("kimi-k2.5", TEXT_IMAGE_VIDEO_INPUT, 262_144, 32_768),
    model_template("kimi-k2-thinking", TEXT_ONLY_INPUT, 262_144, 32_768),
    model_template("moonshot-v1", TEXT_ONLY_INPUT, 131_072, 1024),
];

const NVIDIA_NIM_BASE_URLS: &[ProviderBaseUrlTemplate] = &[ProviderBaseUrlTemplate {
    id: "official",
    label: "NVIDIA NIM API",
    base_url: "https://integrate.api.nvidia.com/v1",
}];

const NVIDIA_NIM_MODELS: &[ModelTemplate] = &[
    model_template(
        "nemotron-3-nano-30b-a3b-reasoning",
        TEXT_ONLY_INPUT,
        1_000_000,
        1024,
    ),
    model_template("nemotron-3-super", TEXT_ONLY_INPUT, 1_000_000, 1024),
    model_template("nemotron-3-ultra", TEXT_ONLY_INPUT, 1_000_000, 1024),
    model_template(
        "nemotron-3-nano-omni-30b-a3b-reasoning",
        TEXT_IMAGE_VIDEO_AUDIO_INPUT,
        1_000_000,
        1024,
    ),
];

const fn model_template(
    api_model: &'static str,
    input_modalities: &'static [ModelModality],
    max_context_tokens: usize,
    max_completion_tokens: usize,
) -> ModelTemplate {
    ModelTemplate {
        name: api_model,
        api_model,
        input_modalities,
        output_modalities: TEXT_ONLY_OUTPUT,
        max_retries: 20,
        max_context_tokens,
        max_completion_tokens,
        parallel_tool_calls: true,
    }
}

const BUILTIN_PROVIDER_TEMPLATES: [ProviderTemplate; 8] = [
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
    ProviderTemplate {
        id: "qwen",
        name: "Qwen / Alibaba Cloud Model Studio",
        base_urls: QWEN_BASE_URLS,
        models: QWEN_MODELS,
    },
    ProviderTemplate {
        id: "openai",
        name: "OpenAI",
        base_urls: OPENAI_BASE_URLS,
        models: OPENAI_MODELS,
    },
    ProviderTemplate {
        id: "google_gemini",
        name: "Google Gemini",
        base_urls: GEMINI_BASE_URLS,
        models: GEMINI_MODELS,
    },
    ProviderTemplate {
        id: "zhipu_glm",
        name: "Zhipu / GLM",
        base_urls: GLM_BASE_URLS,
        models: GLM_MODELS,
    },
    ProviderTemplate {
        id: "kimi",
        name: "Kimi / Moonshot AI",
        base_urls: KIMI_BASE_URLS,
        models: KIMI_MODELS,
    },
    ProviderTemplate {
        id: "nvidia_nim",
        name: "NVIDIA Nemotron / NVIDIA NIM",
        base_urls: NVIDIA_NIM_BASE_URLS,
        models: NVIDIA_NIM_MODELS,
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn provider_and_model_template_ids_are_unique() {
        let mut provider_ids = HashSet::new();
        for provider in builtin_provider_templates() {
            assert!(provider_ids.insert(provider.id), "duplicate provider id");
            let mut model_ids = HashSet::new();
            for model in provider.models {
                assert!(
                    model_ids.insert(model.api_model),
                    "duplicate model id in {}",
                    provider.id
                );
            }
        }
    }

    #[test]
    fn new_provider_templates_preserve_key_metadata() {
        let openai = provider_template("openai").unwrap();
        assert_eq!(openai.models[0].api_model, "gpt-5.5");
        assert_eq!(openai.models[0].max_completion_tokens, 131_072);

        let gemini = provider_template("google_gemini").unwrap();
        assert_eq!(
            gemini.base_urls[0].base_url,
            "https://generativelanguage.googleapis.com/v1beta/openai/"
        );
        assert!(
            gemini.models[0]
                .input_modalities
                .contains(&ModelModality::Audio)
        );

        let glm = provider_template("zhipu_glm").unwrap();
        assert_eq!(glm.base_urls.len(), 2);
        assert_eq!(glm.models[0].max_completion_tokens, 128_000);
    }
}
