use crate::storage::AgentRunLogger;
use crate::tools::registry::ToolInvocationRecorder;
use async_trait::async_trait;
use serde_json::Value;

#[derive(Clone)]
pub struct ToolCallMetadataRecorder {
    run_logger: AgentRunLogger,
    tool_call_id: String,
    tool_name: String,
}

impl ToolCallMetadataRecorder {
    pub fn new(
        run_logger: AgentRunLogger,
        tool_call_id: impl Into<String>,
        tool_name: impl Into<String>,
    ) -> Self {
        Self {
            run_logger,
            tool_call_id: tool_call_id.into(),
            tool_name: tool_name.into(),
        }
    }
}

#[async_trait]
impl ToolInvocationRecorder for ToolCallMetadataRecorder {
    async fn update_metadata(&self, metadata: Value) -> anyhow::Result<()> {
        self.run_logger
            .update_tool_call_metadata(self.tool_call_id.clone(), self.tool_name.clone(), metadata)
            .await?;
        Ok(())
    }
}
