use anyhow::{Result, bail};
use async_trait::async_trait;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

#[async_trait]
pub trait ToolHandler: Send + Sync {
    async fn run(&self, arguments: Value) -> Result<Value>;
}

#[async_trait]
impl<F, Fut> ToolHandler for F
where
    F: Fn(Value) -> Fut + Send + Sync,
    Fut: std::future::Future<Output = Result<Value>> + Send,
{
    async fn run(&self, arguments: Value) -> Result<Value> {
        self(arguments).await
    }
}

#[derive(Clone)]
pub struct ToolSpec {
    pub name: String,
    pub help: String,
    pub input_schema: Value,
    pub handler: Arc<dyn ToolHandler>,
    pub is_readonly: bool,
    pub silent: bool,
    pub examples: Vec<String>,
}

impl ToolSpec {
    pub fn new(
        name: impl Into<String>,
        help: impl Into<String>,
        input_schema: Value,
        handler: impl ToolHandler + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            help: help.into(),
            input_schema,
            handler: Arc::new(handler),
            is_readonly: false,
            silent: false,
            examples: Vec::new(),
        }
    }

    pub async fn run(&self, arguments: Value) -> Result<Value> {
        self.handler.run(arguments).await
    }
}

#[derive(Default, Clone)]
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

    pub fn all(&self) -> Vec<ToolSpec> {
        self.tools.values().cloned().collect()
    }

    pub fn merge(&mut self, tools: Vec<ToolSpec>) -> Result<()> {
        for tool in tools {
            self.register(tool)?;
        }
        Ok(())
    }

    pub fn to_openai_tools(&self) -> Value {
        Value::Array(
            self.tools
                .values()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.help,
                            "parameters": to_json_schema(&tool.input_schema),
                        }
                    })
                })
                .collect(),
        )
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
