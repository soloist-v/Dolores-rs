use crate::application::CoreService;
use dolores_infra::config::ConfigTemplateContext;
use dolores_infra::database::model::{
    AgentKind, InstalledMcpServer, McpServerCredential, McpServerManifest, McpServerRegistration,
};
use dolores_infra::tools::discovery::catalog_tools_from_discovered;
use dolores_infra::tools::mcp::McpManager;
use dolores_infra::tools::{SideEffect, Tool};
use dolores_infra::utils::paths::current_exe_dir;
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
}

impl From<&Tool> for TestMcpServerResponse {
    fn from(value: &Tool) -> Self {
        let schema = value.schema();
        Self {
            name: schema.name,
            help: schema.description,
            input_schema: schema.parameters,
            is_readonly: value.policy().side_effect == SideEffect::Read,
        }
    }
}

impl CoreService {
    pub async fn test_mcp_server(
        &self,
        manifest: McpServerManifest,
        registration: McpServerRegistration,
        credential: Option<McpServerCredential>,
    ) -> dolores_infra::Result<Vec<TestMcpServerResponse>> {
        Ok(self
            .discover_mcp_server_definition(manifest, registration, credential)
            .await?
            .0)
    }

    pub(crate) async fn discover_mcp_server_definition(
        &self,
        manifest: McpServerManifest,
        mut registration: McpServerRegistration,
        credential: Option<McpServerCredential>,
    ) -> dolores_infra::Result<(
        Vec<TestMcpServerResponse>,
        Vec<dolores_infra::database::model::GlobalToolCatalogData>,
    )> {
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
        registration.enabled = true;
        registration.allowed_agent_kinds.insert(AgentKind::Main);
        let previous_credential = if let Some(credential) = &credential {
            McpServerCredential::find(self.ctx.data_home().db_pool(), &credential.id).await?
        } else {
            None
        };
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
            let server_id = registration.id.clone();
            let manager = McpManager::new(
                vec![InstalledMcpServer {
                    manifest,
                    registration,
                }],
                context,
                self.ctx.data_home().db_pool().clone(),
            )
            .with_probe_scope(self.probe_scope.clone());
            let discovered = manager
                .discover_server("test", AgentKind::Main, &server_id)
                .await?;
            let responses = discovered
                .tools
                .iter()
                .map(|tool| TestMcpServerResponse::from(tool.handler.as_ref()))
                .collect();
            let catalog = catalog_tools_from_discovered(&discovered);
            anyhow::Ok((responses, catalog))
        }
        .await;
        let _ = tokio::fs::remove_dir_all(test_home).await;
        if let Some(credential) = credential {
            if let Some(previous) = previous_credential {
                let _ = previous.upsert(self.ctx.data_home().db_pool()).await;
            } else {
                let _ = McpServerCredential::delete(self.ctx.data_home().db_pool(), &credential.id)
                    .await;
            }
        }
        result
    }
}
