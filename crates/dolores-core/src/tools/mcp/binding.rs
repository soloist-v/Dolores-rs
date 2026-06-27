use crate::tools::mcp::client::McpClient;
use crate::tools::ToolHandlerOutput;
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone)]
struct McpToolBinding {
    client: Arc<McpClient>,
    remote_tool_name: String,
}
impl McpToolBinding {
    async fn call_tool(&self, arguments: Value) -> anyhow::Result<ToolHandlerOutput> {
        let result = self
            .client
            .call_tool(&self.remote_tool_name, arguments)
            .await?;
        Ok(ToolHandlerOutput::Json(serde_json::to_value(result)?))
    }
}
