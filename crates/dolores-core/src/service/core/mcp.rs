use crate::database::model::{AgentKind, McpServerData};
use crate::service::core::CoreService;
use crate::tools::ToolSpec;
use crate::tools::mcp::McpManager;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TestMcpServerResponse {
    pub name: String,
    pub help: String,
    pub input_schema: Value,
    pub is_readonly: bool,
    pub examples: Vec<String>,
}

impl From<ToolSpec> for TestMcpServerResponse {
    fn from(value: ToolSpec) -> Self {
        Self {
            name: value.name,
            help: value.help,
            input_schema: value.input_schema,
            is_readonly: value.is_readonly,
            examples: value.examples,
        }
    }
}

impl CoreService {
    pub async fn test_mcp_server(
        &self,
        server: McpServerData,
    ) -> crate::Result<Vec<TestMcpServerResponse>> {
        let manager = McpManager::new(vec![server]);
        let tools = manager
            .fetch_tools(
                "test",
                vec![AgentKind::Main, AgentKind::Sub, AgentKind::Recovery],
            )
            .await?;
        Ok(tools.into_iter().map(TestMcpServerResponse::from).collect())
    }
}
