use crate::tools::Tool;
use crate::tools::core::handler::{ToolIcon, ToolOrigin};
use anyhow::Result;
use rig_core::message::{Message, ToolResultContent};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ToolOutput {
    Content(Vec<ToolResultContent>),
    Json(Value),
    Text(String),
    WithSyntheticUserMessages {
        result: ToolResultContent,
        messages: Vec<Message>,
    },
    ContextReset {
        result: ToolResultContent,
        summary: String,
    },
}

impl ToolOutput {
    pub fn result(&self) -> Vec<ToolResultContent> {
        match self {
            Self::Json(value) => vec![ToolResultContent::text(stringify_tool_value(value))],
            Self::Text(text) => vec![ToolResultContent::text(text.clone())],
            Self::WithSyntheticUserMessages { result, .. } | Self::ContextReset { result, .. } => {
                vec![result.clone()]
            }
            ToolOutput::Content(c) => c.clone(),
        }
    }

    pub fn synthetic_user_messages(&self) -> &[Message] {
        match self {
            Self::Json(_) | Self::Text(_) | Self::Content(_) | Self::ContextReset { .. } => &[],
            Self::WithSyntheticUserMessages { messages, .. } => messages,
        }
    }

    pub fn context_reset_summary(&self) -> Option<&str> {
        match self {
            Self::ContextReset { summary, .. } => Some(summary),
            _ => None,
        }
    }
}
#[derive(Default, Clone)]
pub struct ToolView {
    tools: Arc<BTreeMap<String, Arc<Tool>>>,
    disable: Arc<BTreeMap<String, Arc<Tool>>>,
    pub(crate) servers: Arc<std::collections::BTreeSet<String>>,
    pub revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolPresentationSnapshot {
    pub registered_name: String,
    pub origin: ToolOrigin,
    pub emoji: String,
    pub icons: Vec<ToolIcon>,
}

impl ToolView {
    pub fn register(&mut self, tool: Tool) -> Result<Option<Arc<Tool>>> {
        self.register_shared(Arc::new(tool))
    }

    pub fn register_shared(&mut self, tool: Arc<Tool>) -> Result<Option<Arc<Tool>>> {
        let name = tool.name().trim();
        if name.is_empty() {
            anyhow::bail!("tool name must not be empty");
        }
        self.validate_batch(&[tool.clone()])?;
        self.revision += 1;
        Ok(Arc::make_mut(&mut self.tools).insert(name.to_string(), tool))
    }

    pub fn get(&self, name: &str) -> Option<&Tool> {
        let name = name.trim();
        self.tools.get(name).map(Arc::as_ref).or_else(|| {
            self.tools
                .values()
                .find(|tool| tool.aliases().contains(&name))
                .map(Arc::as_ref)
        })
    }

    pub fn get_cloned(&self, name: &str) -> Option<Arc<Tool>> {
        let name = name.trim();
        self.tools.get(name).cloned().or_else(|| {
            self.tools
                .values()
                .find(|tool| tool.aliases().contains(&name))
                .cloned()
        })
    }

    pub fn remove(&mut self, name: &str) -> Option<Arc<Tool>> {
        if let Some(a) = Arc::make_mut(&mut self.tools).remove(name.trim()) {
            self.revision += 1;
            return Some(a);
        }
        let removed = Arc::make_mut(&mut self.disable).remove(name.trim());
        if removed.is_some() {
            self.revision += 1;
        }
        removed
    }

    pub fn into_tools(self) -> Vec<Arc<Tool>> {
        self.tools.values().cloned().collect()
    }

    pub fn merge(&mut self, tools: Vec<Tool>) -> Result<()> {
        for tool in tools {
            self.register(tool)?;
        }
        Ok(())
    }

    pub fn register_batch(&mut self, tools: Vec<Arc<Tool>>) -> Result<()> {
        self.validate_batch(&tools)?;
        if !tools.is_empty() {
            self.revision += 1;
        }
        Arc::make_mut(&mut self.tools).extend(
            tools
                .into_iter()
                .map(|tool| (tool.name().trim().to_string(), tool)),
        );
        Ok(())
    }

    pub fn validate_batch(&self, tools: &[Arc<Tool>]) -> Result<()> {
        let mut names = BTreeMap::new();
        for tool in self
            .tools
            .values()
            .chain(self.disable.values())
            .chain(tools.iter())
        {
            for name in std::iter::once(tool.name()).chain(tool.aliases().iter().copied()) {
                if name.trim().is_empty() || name != name.trim() {
                    anyhow::bail!("tool names and aliases must be nonempty and trimmed");
                }
                if let Some(existing) = names.insert(name, tool)
                    && !Arc::ptr_eq(existing, tool)
                {
                    anyhow::bail!("tool name or alias belongs to another object: {name}");
                }
            }
        }

        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Arc<Tool>)> {
        self.tools.iter().map(|(name, tool)| (name.as_str(), tool))
    }

    pub fn presentation_snapshots(&self) -> Vec<ToolPresentationSnapshot> {
        self.tools
            .values()
            .map(|tool| ToolPresentationSnapshot {
                registered_name: tool.name().to_string(),
                origin: tool.origin(),
                emoji: tool.emoji().to_string(),
                icons: tool.icons().unwrap_or_default().to_vec(),
            })
            .collect()
    }

    pub fn disable(&mut self, name: &str) {
        if let Some(tool) = Arc::make_mut(&mut self.tools).remove(name) {
            self.revision += 1;
            Arc::make_mut(&mut self.disable).insert(name.to_string(), tool);
        }
    }
    pub fn enable(&mut self, name: &str) {
        if let Some(tool) = Arc::make_mut(&mut self.disable).remove(name) {
            self.revision += 1;
            Arc::make_mut(&mut self.tools).insert(name.to_string(), tool);
        }
    }
}

pub fn to_json_schema(input_schema: &Value) -> Value {
    if input_schema
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| {
            matches!(
                kind,
                "object" | "array" | "string" | "number" | "integer" | "boolean" | "null"
            )
        })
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

pub fn stringify_tool_value(value: &Value) -> String {
    if let Some(s) = value.as_str() {
        s.to_string()
    } else {
        serde_json::to_string(value).unwrap_or_else(|_| value.to_string())
    }
}

#[cfg(test)]
mod schema_tests {
    use super::*;
    #[test]
    fn dynamic_object_schema_is_not_mistaken_for_parameter_shorthand() {
        for schema in [
            json!({"type":"object"}),
            json!({"type":"object","additionalProperties":{"type":"string"}}),
        ] {
            assert_eq!(to_json_schema(&schema), schema);
        }
        assert_eq!(
            to_json_schema(&json!({"type":"string"})),
            json!({"type":"string"})
        );
    }
}
