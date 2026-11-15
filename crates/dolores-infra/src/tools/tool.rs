use super::core::error::ToolError;
use super::{
    Invocation, SideEffect, ToolExecutionMode, ToolIcon, ToolOrigin, ToolOutput, ToolSchema,
};
use crate::model::ModelCapabilities;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// Behavior only. Identity, declarations, scheduling and lifetime belong to data.
#[async_trait]
pub trait ToolExecutor: Send + Sync + 'static {
    /// Additional requirements for this particular action of a mixed-mode tool.
    /// Checked against the frozen request's model before acquiring resources.
    fn required_capabilities(&self, _args: &Value) -> ModelCapabilities {
        ModelCapabilities::default()
    }
    async fn execute(&self, args: Value, call: &Invocation) -> Result<ToolOutput, ToolError>;
}

#[derive(Debug, Clone)]
pub struct ExecutionPolicy {
    pub parallel_safe: bool,
    pub side_effect: SideEffect,
    pub idempotent: bool,
    pub timeout: Option<Duration>,
    pub mode: ToolExecutionMode,
    /// Waiting for agents or user input must not reserve their I/O budget.
    pub orchestration: bool,
}

impl Default for ExecutionPolicy {
    fn default() -> Self {
        Self {
            parallel_safe: false,
            side_effect: SideEffect::Write,
            idempotent: false,
            timeout: None,
            mode: ToolExecutionMode::Concurrent,
            orchestration: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolMetadata {
    pub schema: ToolSchema,
    pub toolset: &'static str,
    pub origin: ToolOrigin,
    pub aliases: &'static [&'static str],
    pub icons: Vec<ToolIcon>,
    pub emoji: &'static str,
    pub required_capabilities: ModelCapabilities,
    pub available: bool,
    pub policy: ExecutionPolicy,
}

impl ToolMetadata {
    pub fn new(schema: ToolSchema, toolset: &'static str) -> Self {
        let origin = ToolOrigin::BuiltIn {
            tool_name: schema.name.clone(),
        };
        Self {
            schema,
            toolset,
            origin,
            aliases: &[],
            icons: vec![],
            emoji: "⚡",
            required_capabilities: ModelCapabilities::default(),
            available: true,
            policy: ExecutionPolicy::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProviderCapability {
    WebSearch {
        #[serde(default)]
        options: Value,
    },
}

pub enum ClientContract {
    Function,
    Native {
        protocol: crate::model::ApiProtocol,
        wire_name: String,
        declaration: rig_core::completion::ProviderToolDefinition,
    },
}

pub enum Implementation {
    Client {
        executor: Arc<dyn ToolExecutor>,
        contract: ClientContract,
    },
    Provider(ProviderCapability),
}

/// A concrete capability, interned once per root domain. Deliberately not Clone.
pub struct Tool {
    pub(crate) metadata: ToolMetadata,
    pub(crate) implementation: Implementation,
    pub(crate) resources: Vec<Arc<dyn super::resource::ManagedResource>>,
}

impl Tool {
    pub fn client(metadata: ToolMetadata, executor: impl ToolExecutor) -> Self {
        Self {
            metadata,
            implementation: Implementation::Client {
                executor: Arc::new(executor),
                contract: ClientContract::Function,
            },
            resources: vec![],
        }
    }
    pub fn native_client(
        metadata: ToolMetadata,
        protocol: crate::model::ApiProtocol,
        wire_name: impl Into<String>,
        declaration: rig_core::completion::ProviderToolDefinition,
        executor: impl ToolExecutor,
    ) -> Self {
        Self {
            metadata,
            implementation: Implementation::Client {
                executor: Arc::new(executor),
                contract: ClientContract::Native {
                    protocol,
                    wire_name: wire_name.into(),
                    declaration,
                },
            },
            resources: vec![],
        }
    }
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.metadata.schema.description = description.into();
        self
    }
    pub fn execution_policy(mut self, policy: ExecutionPolicy) -> Self {
        self.metadata.policy = policy;
        self
    }
    pub fn provider(metadata: ToolMetadata, capability: ProviderCapability) -> Self {
        Self {
            metadata,
            implementation: Implementation::Provider(capability),
            resources: vec![],
        }
    }
    pub fn with_resource<R: super::resource::ResourceSpec>(
        mut self,
        resource: &super::resource::ResourceHandle<R>,
    ) -> Self {
        self.resources.push(resource.managed());
        self
    }
    pub fn name(&self) -> &str {
        &self.metadata.schema.name
    }
    pub fn schema(&self) -> ToolSchema {
        self.metadata.schema.clone()
    }
    pub fn toolset(&self) -> &'static str {
        self.metadata.toolset
    }
    pub fn origin(&self) -> ToolOrigin {
        self.metadata.origin.clone()
    }
    pub fn icons(&self) -> Option<&[ToolIcon]> {
        Some(&self.metadata.icons)
    }
    pub fn emoji(&self) -> &'static str {
        self.metadata.emoji
    }
    pub fn aliases(&self) -> &'static [&'static str] {
        self.metadata.aliases
    }
    pub fn execution_mode(&self) -> ToolExecutionMode {
        self.metadata.policy.mode
    }
    pub fn required_model_capabilities(&self) -> &ModelCapabilities {
        &self.metadata.required_capabilities
    }
    pub fn policy(&self) -> &ExecutionPolicy {
        &self.metadata.policy
    }
    pub(crate) async fn execute(
        &self,
        args: Value,
        call: &Invocation,
    ) -> Result<ToolOutput, ToolError> {
        match &self.implementation {
            Implementation::Client { executor, .. } => executor.execute(args, call).await,
            Implementation::Provider(_) => Err(ToolError::other(
                "provider capability cannot be executed by the client",
            )),
        }
    }
}

struct FunctionExecutor<A, F> {
    name: String,
    function: F,
    marker: std::marker::PhantomData<fn(A)>,
}

#[async_trait]
impl<A, F, Fut> ToolExecutor for FunctionExecutor<A, F>
where
    A: serde::de::DeserializeOwned + Send + 'static,
    F: Fn(A, Invocation) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
{
    async fn execute(&self, args: Value, call: &Invocation) -> Result<ToolOutput, ToolError> {
        let args = serde_json::from_value(args).map_err(|error| ToolError::InvalidArgs {
            tool: self.name.clone(),
            message: error.to_string(),
        })?;
        (self.function)(args, call.clone()).await
    }
}

impl Tool {
    pub fn function<A, F, Fut>(
        name: impl Into<String>,
        description: impl Into<String>,
        function: F,
    ) -> Self
    where
        A: serde::de::DeserializeOwned + schemars::JsonSchema + Send + 'static,
        F: Fn(A, Invocation) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        let name = name.into();
        let schema = ToolSchema {
            name: name.clone(),
            description: description.into(),
            parameters: serde_json::to_value(schemars::schema_for!(A))
                .expect("JSON schema is serializable"),
            strict: None,
        };
        Self::client(
            ToolMetadata::new(schema, "function"),
            FunctionExecutor {
                name,
                function,
                marker: std::marker::PhantomData,
            },
        )
    }
}
