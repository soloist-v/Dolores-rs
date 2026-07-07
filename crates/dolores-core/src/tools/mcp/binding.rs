use crate::tools::mcp::client::McpClient;
use crate::tools::ToolHandlerOutput;
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct McpToolBinding {
    pub(super) client: Arc<McpClient>,
    pub(super) remote_tool_name: String,
}
impl McpToolBinding {
    pub(super) async fn call_tool(&self, arguments: Value) -> anyhow::Result<ToolHandlerOutput> {
        let result = self
            .client
            .call_tool(&self.remote_tool_name, arguments)
            .await?;
        Ok(ToolHandlerOutput::Json(serde_json::to_value(result)?))
    }
}
