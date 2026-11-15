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
    template.input_modalities = responses_input_modalities(input_modalities);
    template
}

/// The current Responses codec accepts text and image inputs. Keep the UI
/// contract within that transport's capabilities until audio/video are adapted.
pub(super) const fn responses_input_modalities(
    input: &'static [ModelModality],
) -> &'static [ModelModality] {
    let mut index = 0;
    while index < input.len() {
        if matches!(input[index], ModelModality::Image) {
            return super::TEXT_IMAGE_INPUT;
        }
        index += 1;
    }
    super::TEXT_ONLY_INPUT
}

// Responses controls are nested. Keep each provider's accepted vocabulary explicit.
macro_rules! reasoning_schema {
    ($values:literal) => { concat!(r#"{"type":"object","properties":{"reasoning":{"type":"object","properties":{"effort":{"type":"string","enum":"#,$values,r#", "x-ui":{"component":"segmented","label":"reasoning effort","order":10}}}}}}"#) };
}
pub(super) const RESPONSES_REASONING_STANDARD: &str =
    reasoning_schema!(r#"["none","minimal","low","medium","high","xhigh","max"]"#);
pub(super) const RESPONSES_REASONING_DEEPSEEK: &str =
    reasoning_schema!(r#"["none","low","high","max"]"#);
pub(super) const RESPONSES_REASONING_TOGGLE: &str = reasoning_schema!(r#"["none","high"]"#);
pub(super) const RESPONSES_REASONING_GLM: &str = reasoning_schema!(r#"["low","high","max"]"#);
