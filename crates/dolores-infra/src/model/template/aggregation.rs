use super::alibaba::Alibaba;
use super::anthropic::Anthropic;
use super::deepseek::DeepSeek;
use super::google::Google;
use super::moonshot::Moonshot;
use super::nvidia::NVIDIA;
use super::openai::OpenAI;
use super::xiaomi::XiaoMi;
use super::zhipu::{Zhipu, ZhipuChat};
use super::{Provider, ProviderTemplate};

pub const BUILTIN_PROVIDER_TEMPLATES: [ProviderTemplate; 10] = [
    ProviderTemplate {
        id: XiaoMi::ID,
        name: XiaoMi::NAME,
        icon: XiaoMi::ICON,
        base_urls: XiaoMi::BASE_URLS,
        models: XiaoMi::MODELS,
    },
    ProviderTemplate {
        id: DeepSeek::ID,
        name: DeepSeek::NAME,
        icon: DeepSeek::ICON,
        base_urls: DeepSeek::BASE_URLS,
        models: DeepSeek::MODELS,
    },
    ProviderTemplate {
        id: Alibaba::ID,
        name: Alibaba::NAME,
        icon: Alibaba::ICON,
        base_urls: Alibaba::BASE_URLS,
        models: Alibaba::MODELS,
    },
    ProviderTemplate {
        id: OpenAI::ID,
        name: OpenAI::NAME,
        icon: OpenAI::ICON,
        base_urls: OpenAI::BASE_URLS,
        models: OpenAI::MODELS,
    },
    ProviderTemplate {
        id: Anthropic::ID,
        name: Anthropic::NAME,
        icon: Anthropic::ICON,
        base_urls: Anthropic::BASE_URLS,
        models: Anthropic::MODELS,
    },
    ProviderTemplate {
        id: Google::ID,
        name: Google::NAME,
        icon: Google::ICON,
        base_urls: Google::BASE_URLS,
        models: Google::MODELS,
    },
    ProviderTemplate {
        id: Zhipu::ID,
        name: Zhipu::NAME,
        icon: Zhipu::ICON,
        base_urls: Zhipu::BASE_URLS,
        models: Zhipu::MODELS,
    },
    ProviderTemplate {
        id: ZhipuChat::ID,
        name: ZhipuChat::NAME,
        icon: ZhipuChat::ICON,
        base_urls: ZhipuChat::BASE_URLS,
        models: ZhipuChat::MODELS,
    },
    ProviderTemplate {
        id: Moonshot::ID,
        name: Moonshot::NAME,
        icon: Moonshot::ICON,
        base_urls: Moonshot::BASE_URLS,
        models: Moonshot::MODELS,
    },
    ProviderTemplate {
        id: NVIDIA::ID,
        name: NVIDIA::NAME,
        icon: NVIDIA::ICON,
        base_urls: NVIDIA::BASE_URLS,
        models: NVIDIA::MODELS,
    },
];
