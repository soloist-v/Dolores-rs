use crate::database::model::{AgentKind, McpServerData};
use crate::service::core::CoreService;
use crate::tools::mcp::McpManager;

impl CoreService {
    pub async fn test_mcp_server(&self, server: McpServerData) -> crate::Result<()> {
        let manager = McpManager::new(vec![server]);
        manager
            .fetch_tools(
                "test",
                vec![AgentKind::Main, AgentKind::Sub, AgentKind::Recovery],
            )
            .await?;
        Ok(())
    }
}
