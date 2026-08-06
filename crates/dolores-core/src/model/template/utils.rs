use super::{
    DEFAULT_MAX_PARALLEL_TOOL_CALLS, EMPTY_ADDITIONAL_PARAMS, ModelTemplate, TEXT_ONLY_OUTPUT,
};
use crate::model::{ApiProtocol, ModelModality};

pub(super) const fn model_template(
    api_model: &'static str,
    input_modalities: &'static [ModelModality],
    max_context_tokens: usize,
    max_completion_tokens: usize,
) -> ModelTemplate {
    ModelTemplate {
        name: api_model,
        api_model,
        api_protocol: ApiProtocol::OpenAiChatCompletions,
        input_modalities,
        output_modalities: TEXT_ONLY_OUTPUT,
        max_retries: 20,
        max_context_tokens,
        max_completion_tokens,
        max_parallel_tool_calls: DEFAULT_MAX_PARALLEL_TOOL_CALLS,
        additional_params_schema: EMPTY_ADDITIONAL_PARAMS,
        default_additional_params: EMPTY_ADDITIONAL_PARAMS,
    }
}

pub(super) const fn responses_model_template(
    api_model: &'static str,
    input_modalities: &'static [ModelModality],
    max_context_tokens: usize,
    max_completion_tokens: usize,
) -> ModelTemplate {
    let mut template = model_template(
        api_model,
        input_modalities,
        max_context_tokens,
        max_completion_tokens,
    );
    template.api_protocol = ApiProtocol::OpenAiResponses;
    template
}
