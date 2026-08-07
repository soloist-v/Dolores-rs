use crate::model::{ApiProtocol, ModelProfile};
use crate::storage::PrivateDir;
use crate::tools::core::handler::{ToolHandler, ToolIcon, ToolOrigin};
use anyhow::Result;
use async_trait::async_trait;
use rig_core::OneOrMany;
use rig_core::message::{Message, ToolResultContent};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[async_trait]
pub trait ToolInvocationRecorder: Send + Sync {
    async fn update_metadata(&self, metadata: Value) -> Result<()>;
}

#[derive(Clone)]
pub struct ToolInvocationContext {
    pub agent_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub run_id: String,
    pub workspace_root: PathBuf,
    pub private_dir: PrivateDir,
    pub tool_registry: Arc<parking_lot::Mutex<ToolRegistry>>,
    pub stop_requested: Option<CancellationToken>,
}

impl ToolInvocationContext {
    pub fn for_tool(name: impl Into<String>) -> Self {
        Self {
            agent_id: "".to_string(),
            tool_call_id: "".to_string(),
            tool_name: name.into(),
            run_id: "".to_string(),
            workspace_root: Default::default(),
            private_dir: PrivateDir::new(""),
            tool_registry: Arc::new(parking_lot::Mutex::new(ToolRegistry::default())),
            stop_requested: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ToolHandlerOutput {
    Content(OneOrMany<ToolResultContent>),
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

impl ToolHandlerOutput {
    pub fn result(&self) -> OneOrMany<ToolResultContent> {
        match self {
            Self::Json(value) => {
                OneOrMany::one(ToolResultContent::text(stringify_tool_value(value)))
            }
            Self::Text(text) => OneOrMany::one(ToolResultContent::text(text.clone())),
            Self::WithSyntheticUserMessages { result, .. } | Self::ContextReset { result, .. } => {
                OneOrMany::one(result.clone())
            }
            ToolHandlerOutput::Content(c) => c.clone(),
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
#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn ToolHandler>>,
    disable: BTreeMap<String, Arc<dyn ToolHandler>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolPresentationSnapshot {
    pub registered_name: String,
    pub origin: ToolOrigin,
    pub emoji: String,
    pub icons: Vec<ToolIcon>,
}

impl ToolRegistry {
    pub fn register(&mut self, tool: Box<dyn ToolHandler>) -> Result<Option<Arc<dyn ToolHandler>>> {
        self.register_shared(Arc::from(tool))
    }

    pub fn register_shared(
        &mut self,
        tool: Arc<dyn ToolHandler>,
    ) -> Result<Option<Arc<dyn ToolHandler>>> {
        let name = tool.name().trim();
        if name.is_empty() {
            anyhow::bail!("tool name must not be empty");
        }
        Ok(self.tools.insert(name.to_string(), tool))
    }

    pub fn get(&self, name: &str) -> Option<&dyn ToolHandler> {
        let name = name.trim();
        self.tools.get(name).map(Arc::as_ref).or_else(|| {
            self.tools
                .values()
                .find(|tool| tool.aliases().contains(&name))
                .map(Arc::as_ref)
        })
    }

    pub fn get_cloned(&self, name: &str) -> Option<Arc<dyn ToolHandler>> {
        let name = name.trim();
        self.tools.get(name).cloned().or_else(|| {
            self.tools
                .values()
                .find(|tool| tool.aliases().contains(&name))
                .cloned()
        })
    }

    pub fn remove(&mut self, name: &str) -> Option<Arc<dyn ToolHandler>> {
        if let Some(a) = self.tools.remove(name.trim()) {
            return Some(a);
        }
        self.disable.remove(name.trim())
    }

    pub fn into_tools(self) -> Vec<Arc<dyn ToolHandler>> {
        self.tools.into_values().collect()
    }

    pub fn merge(&mut self, tools: Vec<Box<dyn ToolHandler>>) -> Result<()> {
        for tool in tools {
            self.register(tool)?;
        }
        Ok(())
    }

    pub fn register_batch(&mut self, tools: Vec<Arc<dyn ToolHandler>>) -> Result<()> {
        self.validate_batch(&tools)?;
        self.tools.extend(
            tools
                .into_iter()
                .map(|tool| (tool.name().trim().to_string(), tool)),
        );
        Ok(())
    }

    pub fn validate_batch(&self, tools: &[Arc<dyn ToolHandler>]) -> Result<()> {
        let mut incoming = BTreeMap::new();
        for tool in tools {
            let name = tool.name().trim().to_string();
            if name.is_empty() {
                anyhow::bail!("tool name must not be empty");
            }
            if incoming.insert(name.clone(), Arc::clone(tool)).is_some() {
                anyhow::bail!("duplicate tool name in batch: {name}");
            }
        }

        for (name, tool) in &incoming {
            if let Some(existing) = self.tools.get(name)
                && existing.origin() != tool.origin()
            {
                anyhow::bail!("tool name is already registered by another origin: {name}");
            }
        }

        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Arc<dyn ToolHandler>)> {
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

    pub fn to_rig_tools(
        &self,
        profile: &ModelProfile,
        api_protocol: ApiProtocol,
    ) -> Vec<rig_core::completion::ToolDefinition> {
        self.tools
            .values()
            .filter(|tool| {
                profile
                    .capabilities
                    .supports(tool.required_model_capabilities())
                    && tool.supports_api_protocol(api_protocol)
            })
            .map(|tool| {
                let schema = tool.schema();
                rig_core::completion::ToolDefinition {
                    name: schema.name,
                    description: schema.description,
                    parameters: to_json_schema(&schema.parameters),
                }
            })
            .collect()
    }

    pub fn disable(&mut self, name: &str) {
        if let Some(tool) = self.tools.remove(name) {
            self.disable.insert(name.to_string(), tool);
        }
    }
    pub fn enable(&mut self, name: &str) {
        if let Some(tool) = self.disable.remove(name) {
            self.tools.insert(name.to_string(), tool);
        }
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

pub fn stringify_tool_value(value: &Value) -> String {
    if let Some(s) = value.as_str() {
        s.to_string()
    } else {
        serde_json::to_string(value).unwrap_or_else(|_| value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::core::error::ToolError;
    use crate::tools::core::handler::ToolSchema;

    struct TestHandler {
        name: String,
    }

    #[async_trait]
    impl ToolHandler for TestHandler {
        fn name(&self) -> &str {
            &self.name
        }

        fn aliases(&self) -> &'static [&'static str] {
            &["legacy-test-tool"]
        }

        fn toolset(&self) -> &'static str {
            "test"
        }

        fn schema(&self) -> ToolSchema {
            ToolSchema {
                name: self.name.clone(),
                description: "test tool".to_string(),
                parameters: json!({}),
                strict: None,
            }
        }

        async fn execute(
            &self,
            _args: Value,
            _ctx: &ToolInvocationContext,
        ) -> Result<ToolHandlerOutput, ToolError> {
            Ok(ToolHandlerOutput::Json(Value::Null))
        }
    }

    #[test]
    fn schema_generation_marks_required() {
        let schema = to_json_schema(&json!({"path": "string", "limit": "integer optional"}));
        assert_eq!(schema["required"], json!(["path"]));
        assert_eq!(schema["properties"]["limit"]["type"], "integer");
    }

    #[test]
    fn registry_supports_runtime_names_and_aliases() {
        let mut registry = ToolRegistry::default();
        registry
            .register(Box::new(TestHandler {
                name: "dynamic-test-tool".to_string(),
            }))
            .unwrap();

        assert_eq!(
            registry.get("dynamic-test-tool").unwrap().name(),
            "dynamic-test-tool"
        );
        assert_eq!(
            registry.get("legacy-test-tool").unwrap().name(),
            "dynamic-test-tool"
        );
    }

    #[test]
    fn registry_rejects_blank_names() {
        let mut registry = ToolRegistry::default();
        let error = registry
            .register(Box::new(TestHandler {
                name: "  ".to_string(),
            }))
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "tool name must not be empty");
    }

    #[test]
    fn presentation_snapshot_uses_handler_metadata() {
        let mut registry = ToolRegistry::default();
        registry
            .register(Box::new(TestHandler {
                name: "dynamic-test-tool".to_string(),
            }))
            .unwrap();

        let snapshots = registry.presentation_snapshots();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].registered_name, "dynamic-test-tool");
        assert_eq!(
            snapshots[0].origin,
            ToolOrigin::BuiltIn {
                tool_name: "dynamic-test-tool".into(),
            }
        );
        assert_eq!(snapshots[0].emoji, "⚡");
        assert!(snapshots[0].icons.is_empty());
    }

    struct OriginHandler {
        name: String,
        origin: ToolOrigin,
    }

    #[async_trait]
    impl ToolHandler for OriginHandler {
        fn name(&self) -> &str {
            &self.name
        }

        fn origin(&self) -> ToolOrigin {
            self.origin.clone()
        }

        fn toolset(&self) -> &'static str {
            "test"
        }

        fn schema(&self) -> ToolSchema {
            ToolSchema {
                name: self.name.clone(),
                description: "test tool".to_string(),
                parameters: json!({}),
                strict: None,
            }
        }

        async fn execute(
            &self,
            _args: Value,
            _ctx: &ToolInvocationContext,
        ) -> Result<ToolHandlerOutput, ToolError> {
            Ok(ToolHandlerOutput::Json(Value::Null))
        }
    }

    #[test]
    fn batch_registration_is_atomic_on_duplicate_names() {
        let mut registry = ToolRegistry::default();
        let tools = vec![
            Arc::new(TestHandler {
                name: "duplicate".into(),
            }) as Arc<dyn ToolHandler>,
            Arc::new(TestHandler {
                name: "duplicate".into(),
            }) as Arc<dyn ToolHandler>,
        ];

        assert!(registry.register_batch(tools).is_err());
        assert!(registry.get("duplicate").is_none());
    }

    #[test]
    fn batch_registration_rejects_name_owned_by_another_origin() {
        let mut registry = ToolRegistry::default();
        registry
            .register(Box::new(TestHandler {
                name: "shared".into(),
            }))
            .unwrap();
        let incoming = Arc::new(OriginHandler {
            name: "shared".into(),
            origin: ToolOrigin::Mcp {
                server_id: "server".into(),
                remote_tool_name: "shared".into(),
            },
        }) as Arc<dyn ToolHandler>;

        assert!(registry.register_batch(vec![incoming]).is_err());
        assert!(matches!(
            registry.get("shared").unwrap().origin(),
            ToolOrigin::BuiltIn { .. }
        ));
    }
}
