mod actions;
mod contract;
#[cfg(test)]
mod tests;

use super::{McpManager, McpRuntime};
use crate::tools::{
    Invocation, SideEffect, Tool, ToolError, ToolExecutionMode, ToolExecutor, ToolMetadata,
    ToolOutput,
};
use async_trait::async_trait;
use contract::Action;
pub use contract::{NAME, catalog_schema};
use serde_json::Value;

pub struct McpManagement {
    manager: McpManager,
    runtime: McpRuntime,
    edit: tokio::sync::Mutex<()>,
}
impl McpManagement {
    pub fn new(manager: McpManager, runtime: McpRuntime) -> Self {
        Self {
            manager,
            runtime,
            edit: Default::default(),
        }
    }
    pub fn into_tool(self) -> Tool {
        let mut metadata = ToolMetadata::new(catalog_schema(), "mcp_management");
        metadata.policy.mode = ToolExecutionMode::Barrier;
        metadata.policy.orchestration = true;
        metadata.policy.side_effect = SideEffect::Network;
        metadata.emoji = "🔌";
        Tool::client(metadata, self)
    }
}
#[async_trait]
impl ToolExecutor for McpManagement {
    async fn execute(&self, arguments: Value, call: &Invocation) -> Result<ToolOutput, ToolError> {
        let action: Action =
            serde_json::from_value(arguments).map_err(|e| ToolError::InvalidArgs {
                tool: NAME.into(),
                message: e.to_string(),
            })?;
        if let Action::List {
            query,
            offset,
            limit,
        } = action
        {
            return Ok(ToolOutput::Json(
                self.list(
                    query.as_deref(),
                    offset.unwrap_or(0),
                    limit.unwrap_or(10).clamp(1, 20),
                    call,
                )
                .await?,
            ));
        }
        let _edit = self.edit.lock().await;
        self.check_admission(call).await?;
        let result = match action {
            Action::Register {
                id,
                name,
                description,
                tags,
                server,
                client,
                tool_names,
            } => {
                let id = self
                    .register(id, name, description, tags, server, client, call)
                    .await?;
                self.load(&id, tool_names.as_deref(), call).await?
            }
            Action::Load {
                server_id,
                tool_names,
            } => self.load(&server_id, tool_names.as_deref(), call).await?,
            Action::Unload {
                server_id,
                tool_names,
            } => self.unload(&server_id, tool_names.as_deref(), call).await?,
            Action::Persist {
                server_id,
                revision,
            } => self.persist(&server_id, &revision, call).await?,
            Action::List { .. } => unreachable!(),
        };
        Ok(ToolOutput::Json(result))
    }
}
