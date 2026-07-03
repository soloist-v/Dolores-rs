use crate::model::{ModelCapabilities, ModelProfile};
use crate::storage::PrivateDir;
use anyhow::{bail, Result};
use async_trait::async_trait;
use rig_core::message::Message;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

#[async_trait]
pub trait ToolInvocationRecorder: Send + Sync {
    async fn update_metadata(&self, metadata: Value) -> Result<()>;
}

#[async_trait]
pub trait ToolHandler: Send + Sync {
    async fn run(
        &self,
        context: ToolInvocationContext,
        arguments: Value,
    ) -> Result<ToolHandlerOutput>;
}

struct ValueToolHandler<F> {
    handler: F,
}

#[async_trait]
impl<F, Fut> ToolHandler for ValueToolHandler<F>
where
    F: Fn(Value) -> Fut + Send + Sync,
    Fut: std::future::Future<Output = Result<Value>> + Send,
{
    async fn run(
        &self,
        _context: ToolInvocationContext,
        arguments: Value,
    ) -> Result<ToolHandlerOutput> {
        Ok(ToolHandlerOutput::Json((self.handler)(arguments).await?))
    }
}

struct ContextToolHandler<F> {
    handler: F,
}

#[async_trait]
impl<F, Fut> ToolHandler for ContextToolHandler<F>
where
    F: Fn(ToolInvocationContext, Value) -> Fut + Send + Sync,
    Fut: std::future::Future<Output = Result<ToolHandlerOutput>> + Send,
{
    async fn run(
        &self,
        context: ToolInvocationContext,
        arguments: Value,
    ) -> Result<ToolHandlerOutput> {
        (self.handler)(context, arguments).await
    }
}

#[derive(Clone)]
pub struct ToolInvocationContext {
    pub tool_call_id: String,
    pub tool_name: String,
    pub run_id: String,
    pub workspace_root: PathBuf,
    pub private_dir: PrivateDir,
    pub recorder: Option<Arc<dyn ToolInvocationRecorder>>,
}

impl ToolInvocationContext {
    pub fn for_tool(name: impl Into<String>) -> Self {
        Self {
            tool_call_id: "".to_string(),
            tool_name: name.into(),
            run_id: "".to_string(),
            workspace_root: Default::default(),
            private_dir: PrivateDir::new(""),
            recorder: None,
        }
    }

    pub async fn update_metadata(&self, metadata: Value) -> Result<()> {
        if let Some(recorder) = &self.recorder {
            recorder.update_metadata(metadata).await?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub enum ToolHandlerOutput {
    Json(Value),
    Text(String),
    WithSyntheticUserMessages {
        result: Value,
        messages: Vec<Message>,
    },
}

impl ToolHandlerOutput {
    pub fn result_value(&self) -> Value {
        match self {
            Self::Json(value) => value.clone(),
            Self::Text(text) => Value::String(text.clone()),
            Self::WithSyntheticUserMessages { result, .. } => result.clone(),
        }
    }

    pub fn result_text(&self) -> String {
        stringify_tool_value(&self.result_value())
    }

    pub fn synthetic_user_messages(&self) -> &[Message] {
        match self {
            Self::Json(_) | Self::Text(_) => &[],
            Self::WithSyntheticUserMessages { messages, .. } => messages,
        }
    }

    pub fn into_result_value(self) -> Value {
        match self {
            Self::Json(value) => value,
            Self::Text(text) => Value::String(text),
            Self::WithSyntheticUserMessages { result, .. } => result,
        }
    }
}

pub struct ToolSpec {
    pub name: String,
    pub help: String,
    pub input_schema: Value,
    pub handler: Box<dyn ToolHandler>,
    pub is_readonly: bool,
    pub examples: Vec<String>,
    pub required_model_capabilities: ModelCapabilities,
}

impl ToolSpec {
    pub fn new<F, Fut>(
        name: impl Into<String>,
        help: impl Into<String>,
        input_schema: Value,
        handler: F,
    ) -> Self
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<Value>> + Send,
    {
        Self {
            name: name.into(),
            help: help.into(),
            input_schema,
            handler: Box::new(ValueToolHandler { handler }),
            is_readonly: false,
            examples: Vec::new(),
            required_model_capabilities: ModelCapabilities::default(),
        }
    }

    pub fn new_with_context<F, Fut>(
        name: impl Into<String>,
        help: impl Into<String>,
        input_schema: Value,
        handler: F,
    ) -> Self
    where
        F: Fn(ToolInvocationContext, Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<ToolHandlerOutput>> + Send,
    {
        Self {
            name: name.into(),
            help: help.into(),
            input_schema,
            handler: Box::new(ContextToolHandler { handler }),
            is_readonly: false,
            examples: Vec::new(),
            required_model_capabilities: ModelCapabilities::default(),
        }
    }

    pub async fn run(&self, arguments: Value) -> Result<Value> {
        Ok(self
            .run_with_context(ToolInvocationContext::for_tool(&self.name), arguments)
            .await?
            .into_result_value())
    }

    pub async fn run_with_context(
        &self,
        context: ToolInvocationContext,
        arguments: Value,
    ) -> Result<ToolHandlerOutput> {
        self.handler.run(context, arguments).await
    }

    pub fn require_model_capabilities(mut self, required: ModelCapabilities) -> Self {
        self.required_model_capabilities = required;
        self
    }

    pub fn is_supported_by(&self, profile: Option<&ModelProfile>) -> bool {
        let required = &self.required_model_capabilities;
        profile
            .map(|profile| profile.capabilities.supports(required))
            .unwrap_or_else(|| ModelCapabilities::default().supports(required))
    }
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, ToolSpec>,
}

impl ToolRegistry {
    pub fn register(&mut self, tool: ToolSpec) -> Result<()> {
        if tool.name.trim().is_empty() {
            bail!("tool name must not be empty");
        }
        self.tools.insert(tool.name.trim().to_string(), tool);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&ToolSpec> {
        self.tools.get(name.trim())
    }

    pub fn remove(&mut self, name: &str) -> Option<ToolSpec> {
        self.tools.remove(name.trim())
    }

    pub fn into_tools(self) -> Vec<ToolSpec> {
        self.tools.into_values().collect()
    }

    pub fn merge(&mut self, tools: Vec<ToolSpec>) -> Result<()> {
        for tool in tools {
            self.register(tool)?;
        }
        Ok(())
    }

    pub fn to_rig_tools(
        &self,
        profile: Option<&ModelProfile>,
    ) -> Vec<rig_core::completion::ToolDefinition> {
        self.tools
            .values()
            .filter(|tool| tool.is_supported_by(profile))
            .map(|tool| rig_core::completion::ToolDefinition {
                name: tool.name.clone(),
                description: tool.help.clone(),
                parameters: to_json_schema(&tool.input_schema),
            })
            .collect()
    }
}

pub fn to_json_schema(input_schema: &Value) -> Value {
    if input_schema.get("type").and_then(Value::as_str) == Some("object")
        && input_schema.get("properties").is_some()
    {
        return input_schema.clone();
    }
    let Some(obj) = input_schema.as_object() else {
        return json!({"type": "object", "properties": {}});
    };
    let mut properties = Map::new();
    let mut required = Vec::new();
    for (name, spec) in obj {
        properties.insert(name.clone(), property_schema(spec));
        if !is_optional(spec) {
            required.push(Value::String(name.clone()));
        }
    }
    let mut schema = json!({"type": "object", "properties": properties});
    if !required.is_empty() {
        schema["required"] = Value::Array(required);
    }
    schema
}

fn property_schema(spec: &Value) -> Value {
    if spec.get("type").is_some() {
        return spec.clone();
    }
    let description = spec.as_str().unwrap_or("").to_string();
    let lowered = description.to_lowercase();
    let value_type = if lowered.starts_with("boolean") {
        "boolean"
    } else if lowered.starts_with("integer") {
        "integer"
    } else if lowered.starts_with("number") {
        "number"
    } else if lowered.starts_with("array") {
        "array"
    } else if lowered.starts_with("object") {
        "object"
    } else {
        "string"
    };
    json!({"type": value_type, "description": description})
}

fn is_optional(spec: &Value) -> bool {
    spec.get("optional")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || spec
            .as_str()
            .unwrap_or("")
            .to_lowercase()
            .contains("optional")
}

fn stringify_tool_value(value: &Value) -> String {
    if let Some(s) = value.as_str() {
        s.to_string()
    } else {
        serde_json::to_string(value).unwrap_or_else(|_| value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_generation_marks_required() {
        let schema = to_json_schema(&json!({"path": "string", "limit": "integer optional"}));
        assert_eq!(schema["required"], json!(["path"]));
        assert_eq!(schema["properties"]["limit"]["type"], "integer");
    }
}
