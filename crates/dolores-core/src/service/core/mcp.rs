use crate::config::ConfigTemplateContext;
use crate::database::model::{AgentKind, McpServerData};
use crate::service::core::CoreService;
use crate::tools::ToolSpec;
use crate::tools::mcp::McpManager;
use crate::utils::paths::current_exe_dir;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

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
        mut server: McpServerData,
    ) -> crate::Result<Vec<TestMcpServerResponse>> {
        let ctx = ConfigTemplateContext {
            exe_dir: current_exe_dir().unwrap_or(PathBuf::new()),
            data_home: self.ctx.data_home().root().to_path_buf(),
            tools_dir: self.ctx.data_home().tools_dir().to_path_buf(),
            session_dir: self.ctx.data_home().test_dir().session().to_path_buf(),
            workspace: self.ctx.data_home().test_dir().workspace().to_path_buf(),
        };
        if let Some(cwd) = server.cwd.take() {
            server.cwd = Some(ctx.render(cwd.as_str()).unwrap_or(cwd));
        }
        if let Some(command) = server.command.take() {
            server.command = Some(ctx.render(command.as_str()).unwrap_or(command));
        }
        let args = std::mem::take(&mut server.args);
        server.args = ctx.render_all(args.iter()).unwrap_or(args);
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
