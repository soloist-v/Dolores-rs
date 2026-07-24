use crate::config::ConfigTemplateContext;
use crate::database::model::{
    AgentKind, InstalledMcpServer, McpServerCredential, McpServerManifest, McpServerRegistration,
};
use crate::service::core::CoreService;
use crate::tools::mcp::McpManager;
use crate::tools::{SideEffect, ToolHandler};
use crate::utils::paths::current_exe_dir;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TestMcpServerResponse {
    pub name: String,
    pub help: String,
    pub input_schema: Value,
    pub is_readonly: bool,
    pub examples: Vec<String>,
}

impl From<&dyn ToolHandler> for TestMcpServerResponse {
    fn from(value: &dyn ToolHandler) -> Self {
        let schema = value.schema();
        Self {
            name: schema.name,
            help: schema.description,
            input_schema: schema.parameters,
            is_readonly: value.side_effect() == SideEffect::Read,
            examples: value.examples(),
        }
    }
}

impl CoreService {
    pub async fn test_mcp_server(
        &self,
        manifest: McpServerManifest,
        mut registration: McpServerRegistration,
        credential: Option<McpServerCredential>,
    ) -> crate::Result<Vec<TestMcpServerResponse>> {
        manifest.validate()?;
        if manifest.id != registration.id {
            anyhow::bail!("MCP test manifest and registration ids do not match");
        }
        let test_home = self
            .ctx
            .data_home()
            .mcp_servers_dir()
            .join(format!(".test-{}", Uuid::now_v7()));
        tokio::fs::create_dir(&test_home).await?;
        registration.home_dir = test_home.to_string_lossy().to_string();
        if let Some(credential) = &credential {
            credential.upsert(self.ctx.data_home().db_pool()).await?;
        }
        let result = async {
            manifest.write(&test_home).await?;
            let context = ConfigTemplateContext {
                exe_dir: current_exe_dir().unwrap_or(PathBuf::new()),
                data_home: self.ctx.data_home().root().to_path_buf(),
                mcp_servers_dir: self.ctx.data_home().mcp_servers_dir().to_path_buf(),
                session_dir: self.ctx.data_home().test_dir().session().to_path_buf(),
                workspace: self.ctx.data_home().test_dir().workspace().to_path_buf(),
            };
            let manager = McpManager::new(
                vec![InstalledMcpServer {
                    manifest,
                    registration,
                }],
                context,
                self.ctx.data_home().db_pool().clone(),
            );
            let tools = manager
                .fetch_tools(
                    "test",
                    vec![AgentKind::Main, AgentKind::Sub, AgentKind::Recovery],
                )
                .await?;
            anyhow::Ok(
                tools
                    .iter()
                    .map(|tool| TestMcpServerResponse::from(tool.as_ref()))
                    .collect(),
            )
        }
        .await;
        let _ = tokio::fs::remove_dir_all(test_home).await;
        if let Some(credential) = credential {
            let _ =
                McpServerCredential::delete(self.ctx.data_home().db_pool(), &credential.id).await;
        }
        result
    }
}
