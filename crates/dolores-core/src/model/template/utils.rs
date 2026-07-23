use super::{EMPTY_ADDITIONAL_PARAMS, ModelTemplate, REASONING_EFFORT_SCHEMA, TEXT_ONLY_OUTPUT};
use crate::model::ModelModality;

pub(super) const fn model_template(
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
        additional_params_schema: REASONING_EFFORT_SCHEMA,
        default_additional_params: EMPTY_ADDITIONAL_PARAMS,
    }
}
