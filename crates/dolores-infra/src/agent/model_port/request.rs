use super::*;

pub(in crate::agent) fn apply_parallel_tool_call_hint(
    params: &mut Value,
    api_protocol: ApiProtocol,
    max_parallel_tool_calls: usize,
) {
    if api_protocol != ApiProtocol::AnthropicMessages
        && max_parallel_tool_calls > 1
        && params.get("parallel_tool_calls").is_none()
    {
        params["parallel_tool_calls"] = json!(true);
    }
}

pub(super) fn compile_request(
    mut history: Vec<Message>,
    plan: &RequestPlan,
    model: &RigCompletionModel,
    profile: &ModelProfile,
) -> Result<CompletionRequest> {
    let prompt = history.pop().ok_or_else(|| {
        AgentRunError::ProtocolError("model request requires an actual context message".into())
    })?;
    let mut request = CompletionRequest::new(prompt)
        .messages(history)
        .temperature(profile.temperature);
    if let Some(max_tokens) = profile
        .max_completion_tokens
        .and_then(|value| u64::try_from(value).ok())
    {
        request = request.max_tokens(max_tokens);
    }
    let mut params = profile.additional_params.clone();
    crate::model::tools::validate_additional_params(&params)
        .map_err(|error| AgentRunError::ProtocolError(error.to_string()))?;
    if !plan.declarations().is_empty() {
        request = request
            .tools(plan.declarations().to_vec())
            .tool_choice(ToolChoice::Auto);
        apply_parallel_tool_call_hint(
            &mut params,
            model.api_protocol(),
            profile.max_parallel_tool_calls,
        );
    }
    if params.as_object().is_some_and(|params| !params.is_empty()) {
        request = request.additional_params(params);
    }
    request = request.provider_tools(plan.provider_declarations().to_vec());
    Ok(request)
}
