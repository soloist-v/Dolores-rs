use crate::agent::model_types::{ModelTurnOutput, NormalizedToolCall};
use crate::{Error, Result};
use anyhow::anyhow;
use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::time::{Duration, sleep};

pub type StreamCallback = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone, Default)]
pub struct ModelClientOptions {
    pub max_retries: usize,
    pub stream: bool,
    pub parallel_tool_calls: Option<bool>,
    pub on_stream_text: Option<StreamCallback>,
    pub on_stream_thinking_delta: Option<StreamCallback>,
}

#[derive(Debug, Clone)]
pub struct ModelProfile {
    pub model_id: String,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
}

impl ModelProfile {
    pub fn new(
        model_id: String,
        max_context_tokens: usize,
        max_completion_tokens: usize,
    ) -> Result<Self> {
        if model_id.trim().is_empty() {
            return Err(Error::msg("model_id must not be empty"));
        }
        if max_context_tokens == 0 || max_completion_tokens >= max_context_tokens {
            return Err(Error::msg("invalid model token limits"));
        }
        Ok(Self {
            model_id,
            max_context_tokens,
            max_completion_tokens,
        })
    }
}

#[derive(Clone)]
pub struct ModelClient {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
    max_retries: usize,
    stream: bool,
    parallel_tool_calls: Option<bool>,
    on_stream_text: Option<StreamCallback>,
    on_stream_thinking_delta: Option<StreamCallback>,
}

impl ModelClient {
    pub fn new(
        base_url: String,
        api_key: String,
        model: String,
        options: ModelClientOptions,
    ) -> Self {
        Self {
            client: reqwest::Client::new(),
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            model,
            max_retries: options.max_retries,
            stream: options.stream,
            parallel_tool_calls: options.parallel_tool_calls,
            on_stream_text: options.on_stream_text,
            on_stream_thinking_delta: options.on_stream_thinking_delta,
        }
    }

    pub async fn call(&self, request: Value) -> Result<ModelTurnOutput> {
        let messages = build_messages(&request)?;
        let mut params = json!({
            "model": self.model,
            "messages": messages,
            "temperature": 0.7,
        });
        if self.stream {
            params["stream"] = Value::Bool(true);
            params["stream_options"] = json!({"include_usage": true});
        }
        if request
            .get("tools")
            .and_then(Value::as_array)
            .map(|a| !a.is_empty())
            .unwrap_or(false)
        {
            params["tools"] = request["tools"].clone();
            params["tool_choice"] = request
                .get("tool_choice")
                .cloned()
                .unwrap_or_else(|| json!("auto"));
            if let Some(parallel_tool_calls) = self.parallel_tool_calls {
                params["parallel_tool_calls"] = Value::Bool(parallel_tool_calls);
            }
        }

        let url = format!("{}/chat/completions", self.base_url);
        for attempt in 0..=self.max_retries {
            let response = self
                .client
                .post(&url)
                .bearer_auth(&self.api_key)
                .json(&params)
                .send()
                .await;
            match response {
                Ok(resp) if resp.status().is_success() => {
                    if self.stream {
                        return self.collect_stream(resp).await;
                    }
                    let value = resp.json::<Value>().await?;
                    return normalize_response(value);
                }
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if is_context_limit_status(status, &text) {
                        return Err(Error::context_limit(None, None, "provider", text));
                    }
                    if !is_retryable_status(status) || attempt >= self.max_retries {
                        return Err(anyhow!("model call failed: HTTP {status}: {text}").into());
                    }
                    sleep(Duration::from_secs_f64(retry_sleep_seconds(attempt))).await;
                }
                Err(exc) => {
                    if attempt >= self.max_retries
                        || !(exc.is_connect() || exc.is_timeout() || exc.is_request())
                    {
                        return Err(exc.into());
                    }
                    sleep(Duration::from_secs_f64(retry_sleep_seconds(attempt))).await;
                }
            }
        }
        unreachable!()
    }

    async fn collect_stream(&self, resp: reqwest::Response) -> Result<ModelTurnOutput> {
        let mut assistant = String::new();
        let mut reasoning = String::new();
        let mut finish_reason = String::new();
        let mut prompt_t = None;
        let mut completion_t = None;
        let mut total_t = None;
        let mut slots: Vec<StreamToolSlot> = Vec::new();
        let mut pending = String::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            pending.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(pos) = pending.find('\n') {
                let line = pending[..pos].trim_end_matches('\r').to_string();
                pending = pending[pos + 1..].to_string();
                if !line.starts_with("data:") {
                    continue;
                }
                let data = line.trim_start_matches("data:").trim();
                if data == "[DONE]" || data.is_empty() {
                    continue;
                }
                let Ok(obj) = serde_json::from_str::<Value>(data) else {
                    continue;
                };
                extract_usage(&obj, &mut prompt_t, &mut completion_t, &mut total_t);
                let Some(choice) = obj["choices"].as_array().and_then(|a| a.first()) else {
                    continue;
                };
                if let Some(fr) = choice["finish_reason"].as_str()
                    && !fr.is_empty()
                {
                    finish_reason = fr.to_string();
                }
                let delta = &choice["delta"];
                if let Some(content) = delta["content"].as_str() {
                    assistant.push_str(content);
                    if let Some(cb) = &self.on_stream_text {
                        cb(content);
                    }
                }
                let thinking = delta["reasoning_content"]
                    .as_str()
                    .or_else(|| delta["thinking"].as_str());
                if let Some(t) = thinking {
                    reasoning.push_str(t);
                    if let Some(cb) = &self.on_stream_thinking_delta {
                        cb(t);
                    }
                }
                append_stream_tool_calls(&mut slots, delta["tool_calls"].as_array());
            }
        }
        Ok(ModelTurnOutput {
            assistant_content: assistant,
            tool_calls: normalize_stream_tool_calls(slots),
            reasoning,
            finish_reason,
            usage_prompt_tokens: prompt_t,
            usage_completion_tokens: completion_t,
            usage_total_tokens: total_t,
            raw: Some(json!({"stream": true})),
        })
    }
}

fn build_messages(request: &Value) -> Result<Vec<Value>> {
    let mut messages = Vec::new();
    let system = request
        .get("system")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("request.system is required"))?;
    messages.push(json!({"role": "system", "content": system}));
    if let Some(items) = request.get("messages").and_then(Value::as_array) {
        messages.extend(items.iter().cloned());
    }
    Ok(messages)
}

fn normalize_response(value: Value) -> Result<ModelTurnOutput> {
    let choice = value["choices"]
        .as_array()
        .and_then(|a| a.first())
        .ok_or_else(|| anyhow!("model response has no choices"))?;
    let msg = &choice["message"];
    let mut prompt_t = None;
    let mut completion_t = None;
    let mut total_t = None;
    extract_usage(&value, &mut prompt_t, &mut completion_t, &mut total_t);
    Ok(ModelTurnOutput {
        assistant_content: msg["content"].as_str().unwrap_or("").to_string(),
        tool_calls: normalize_tool_calls(msg["tool_calls"].as_array()),
        reasoning: msg["reasoning_content"]
            .as_str()
            .or_else(|| msg["thinking"].as_str())
            .unwrap_or("")
            .trim()
            .to_string(),
        finish_reason: choice["finish_reason"].as_str().unwrap_or("").to_string(),
        usage_prompt_tokens: prompt_t,
        usage_completion_tokens: completion_t,
        usage_total_tokens: total_t,
        raw: Some(value),
    })
}

fn normalize_tool_calls(calls: Option<&Vec<Value>>) -> Vec<NormalizedToolCall> {
    calls
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(idx, call)| {
            let raw_args = call["function"]["arguments"].clone();
            NormalizedToolCall {
                id: call["id"]
                    .as_str()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("call_{idx}")),
                name: call["function"]["name"]
                    .as_str()
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                arguments: parse_tool_arguments(raw_args),
            }
        })
        .collect()
}

fn parse_tool_arguments(raw: Value) -> Value {
    if raw.is_object() {
        return raw;
    }
    let Some(s) = raw.as_str() else {
        return json!({});
    };
    if s.trim().is_empty() {
        return json!({});
    }
    serde_json::from_str::<Value>(s)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

#[derive(Debug, Clone, Default)]
struct StreamToolSlot {
    id: String,
    name: String,
    arguments: String,
}

fn append_stream_tool_calls(slots: &mut Vec<StreamToolSlot>, calls: Option<&Vec<Value>>) {
    let Some(calls) = calls else { return };
    for (fallback_idx, call) in calls.iter().enumerate() {
        let idx = call["index"]
            .as_u64()
            .map(|v| v as usize)
            .unwrap_or(fallback_idx);
        while slots.len() <= idx {
            slots.push(StreamToolSlot::default());
        }
        let slot = &mut slots[idx];
        if let Some(id) = call["id"].as_str()
            && !id.is_empty()
        {
            slot.id = id.to_string();
        }
        if let Some(name) = call["function"]["name"].as_str() {
            slot.name.push_str(name);
        }
        if let Some(args) = call["function"]["arguments"].as_str() {
            slot.arguments.push_str(args);
        }
    }
}

fn normalize_stream_tool_calls(slots: Vec<StreamToolSlot>) -> Vec<NormalizedToolCall> {
    slots
        .into_iter()
        .enumerate()
        .map(|(idx, slot)| NormalizedToolCall {
            id: if slot.id.is_empty() {
                format!("call_{idx}")
            } else {
                slot.id
            },
            name: slot.name.trim().to_string(),
            arguments: parse_tool_arguments(Value::String(slot.arguments)),
        })
        .collect()
}

fn extract_usage(
    obj: &Value,
    prompt_t: &mut Option<i64>,
    completion_t: &mut Option<i64>,
    total_t: &mut Option<i64>,
) {
    let usage = &obj["usage"];
    if let Some(v) = usage["prompt_tokens"].as_i64() {
        *prompt_t = Some(v);
    }
    if let Some(v) = usage["completion_tokens"].as_i64() {
        *completion_t = Some(v);
    }
    if let Some(v) = usage["total_tokens"].as_i64() {
        *total_t = Some(v);
    }
}

fn is_retryable_status(status: StatusCode) -> bool {
    status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

fn is_context_limit_status(status: StatusCode, text: &str) -> bool {
    if status != StatusCode::BAD_REQUEST && status.as_u16() != 413 {
        return false;
    }
    let text = text.to_lowercase();
    [
        "context_length_exceeded",
        "context length",
        "maximum context",
        "max context",
        "too many tokens",
        "prompt is too long",
        "input is too long",
        "exceeds the context",
        "exceeded token limit",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

fn retry_sleep_seconds(attempt_index: usize) -> f64 {
    (0.5 * 2_f64.powi(attempt_index.min(8) as i32)).min(30.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_arguments() {
        assert_eq!(parse_tool_arguments(json!("{\"x\":1}")), json!({"x": 1}));
    }
}
