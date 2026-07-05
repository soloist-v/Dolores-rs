mod metadata;
mod prompt;

use crate::agent::factory::create_agent;
use crate::agent::{AgentManager, AutonomousAgent};
use crate::config::ConfigTemplateContext;
use crate::database::model::{AgentKind, SessionData, Table, WorkspaceKind};
use crate::storage::{DataHome, SessionStore};
use crate::tools::base::create_base_tools;
use crate::tools::configured::{
    load_configured_tool_specs, load_configured_tools, LoadToolContext,
};
use crate::tools::mcp::McpManager;
use crate::tools::pfs::PfsToolRuntime;
use crate::tools::utils::registry::{ToolHandlerOutput, ToolInvocationContext, ToolSpec};
use crate::tools::ToolRegistry;
use crate::utils::paths::current_exe_dir;
use crate::utils::AsPosixPath;
use crate::{Error, Result};
use anyhow::Context;
use metadata::{SubAgentRequest, SubAgentToolResult};
use prompt::{subagent_input, subagent_rules, SUBAGENT_IDENTITY, SUBAGENT_SYSTEM_PROMPT};
use rig_core::message::UserContent;
use rig_core::OneOrMany;
use serde_json::{json, Value};
use std::path::PathBuf;

pub const SUBAGENT_TOOL_NAME: &str = "subagent";

#[derive(Clone)]
struct SubAgentToolRuntime {
    pub workspace_path: PathBuf,
    pub workspace_kind: WorkspaceKind,
    pub parent_sess_store: SessionStore,
    pub data_home: DataHome,
    pub agent_manager: AgentManager,
    pub pfs_runtime: PfsToolRuntime,
    pub mcp_manager: Option<McpManager>,
}

pub fn create_subagent_tool(ctx: &LoadToolContext) -> ToolSpec {
    let runtime = SubAgentToolRuntime {
        workspace_path: ctx.workspace_path.to_path_buf(),
        workspace_kind: ctx.workspace_kind,
        parent_sess_store: ctx.parent_sess_store.clone(),
        data_home: ctx.data_home.clone(),
        agent_manager: ctx.agent_manager.clone(),
        pfs_runtime: ctx.pfs_runtime.clone(),
        mcp_manager: ctx.mcp_manager.clone(),
    };
    ToolSpec::new_with_context(
        SUBAGENT_TOOL_NAME,
        subagent_help(),
        subagent_input_schema(),
        move |context: ToolInvocationContext, arguments: Value| {
            let runtime = runtime.clone();
            async move {
                Ok(ToolHandlerOutput::Json(serde_json::to_value(
                    runtime.run_once(context, arguments).await?,
                )?))
            }
        },
    )
}

fn subagent_help() -> &'static str {
    "Run a one-shot specialist subagent for a focused task. The subagent uses the same workspace, model, and available tools, but has its own private session log. Use this for complex independent investigation or implementation subtasks; when subtasks are independent, call multiple subagents in the same batch so they can run in parallel. Consume each final answer and child log reference as evidence for the main agent to verify and integrate."
}

fn subagent_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "task": {
                "type": "string",
                "description": "Focused task for the one-shot subagent to complete."
            }
        },
        "required": ["task"],
        "additionalProperties": false
    })
}

impl SubAgentToolRuntime {
    async fn run_once(
        &self,
        context: ToolInvocationContext,
        arguments: Value,
    ) -> Result<SubAgentToolResult> {
        let request: SubAgentRequest =
            serde_json::from_value(arguments).context("failed to parse subagent arguments")?;
        let task = request.task.trim().to_string();
        if task.is_empty() {
            return Err(Error::msg("subagent task must not be empty"));
        }
        let sess_store = self.parent_sess_store.create_subsession().await?;
        let workspace = self.workspace_path.clone();
        let now = chrono::Utc::now();
        let sess = SessionData {
            id: sess_store.session_id().to_string(),
            name: request.task.clone(),
            agent_kind: AgentKind::Sub,
            parent_id: Some(context.agent_id.to_string()),
            current_model_id: None,
            workspace_path: workspace.as_posix_path(),
            workspace_kind: self.workspace_kind.clone(),
            session_dir: sess_store.root().as_posix_path(),
            status: Default::default(),
            metadata: Default::default(),
            conversation_path: sess_store.conversation_db().as_posix_path(),
            created_at: now.clone(),
            updated_at: now,
        };
        sess.upsert(self.data_home.db_pool()).await?;
        let config_template_context = ConfigTemplateContext {
            workspace: workspace.clone(),
            data_home: self.data_home.root().to_path_buf(),
            session_id: sess.id.to_string(),
            session_dir: sess_store.root().to_path_buf(),
            exe_dir: current_exe_dir()?,
            private_dir: sess_store.private_dir().root().to_path_buf(),
            this_dir: PathBuf::new(),
        };
        let tools_cfg =
            load_configured_tool_specs(config_template_context.clone(), crate::config::TOOLS_DIRS)
                .await?;
        let mut tools = load_configured_tools(
            LoadToolContext {
                workspace_path: workspace.as_path(),
                workspace_kind: self.workspace_kind,
                parent_sess_store: &sess_store,
                data_home: &self.data_home,
                agent_manager: &self.agent_manager,
                pfs_runtime: &self.pfs_runtime,
                mcp_manager: &self.mcp_manager,
                config_context: config_template_context,
            },
            tools_cfg.as_slice(),
        )
        .await?;
        let mcp_tools = match self.mcp_manager.as_ref() {
            None => {
                vec![]
            }
            Some(a) => a.get_tools().await.unwrap_or_else(|_| Vec::new()),
        };
        if let Err(e) = tools.merge(mcp_tools) {
            crate::error!("error merge tools: {}", e);
        }
        if let Err(e) = tools.merge(create_base_tools(workspace.as_path()).await?) {
            crate::error!("error merge tools: {}", e);
        }
        let agent_id = sess_store.session_id().to_string();
        let agent = create_agent(
            SUBAGENT_SYSTEM_PROMPT.to_string(),
            SUBAGENT_IDENTITY.to_string(),
            subagent_rules(),
            sess,
            &self.data_home,
            &self.agent_manager,
            Some(sess_store),
            tools,
            false,
        )
        .await?;
        let handle = self.agent_manager.spawn(agent)?;
        let result = handle
            .send_input_and_wait(OneOrMany::one(UserContent::text(subagent_input(&task))))
            .await;
        let _ = handle.stop().await;
        let result = result?;
        Ok(SubAgentToolResult {
            child_id: agent_id,
            status: result.status,
            task,
            final_answer: result.final_answer,
        })
    }
}

struct PreparedSubAgent {
    agent: AutonomousAgent,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_schema_requires_task_only() {
        let schema = subagent_input_schema();
        assert_eq!(schema["required"], json!(["task"]));
        assert_eq!(schema["additionalProperties"], json!(false));
    }
}
