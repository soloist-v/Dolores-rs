use crate::model::ModelCapabilities;

#[derive(Debug, Clone)]
pub struct ProviderData {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub key: String,
}

#[derive(Debug, Clone)]
pub struct ModelData {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub api_model: String,
    pub capabilities: ModelCapabilities,
    pub is_default: bool,
    pub max_retries: usize,
    pub max_context_tokens: Option<usize>,
    pub max_completion_tokens: Option<usize>,
    pub parallel_tool_calls: Option<bool>,
}
