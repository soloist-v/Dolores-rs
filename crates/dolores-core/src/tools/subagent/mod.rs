mod metadata;
mod prompt;

use crate::Result;
use crate::agent::AgentManager;
use crate::agent::factory::create_agent;
use crate::database::model::{AgentKind, SessionData, WorkspaceKind};
use crate::storage::DataHome;
use crate::tools::core::error::ToolError;
use crate::tools::pfs::PfsToolRuntime;
use crate::tools::toolset::ToolSet;
use crate::tools::{ToolHandler, ToolHandlerOutput, ToolInvocationContext, ToolSchema};
use crate::utils::AsPosixPath;
use anyhow::Context;
use async_trait::async_trait;
use metadata::{SubAgentRequest, SubAgentToolResult};
use prompt::{SUBAGENT_IDENTITY, SUBAGENT_SYSTEM_PROMPT, subagent_input, subagent_rules};
use rig_core::message::UserContent;
use serde_json::{Value, json};
use std::path::PathBuf;

pub const NAME: &str = "subagent";
pub(crate) const TOOLSET: &str = "subagent";
pub(crate) const EMOJI: &str = "🧠";

#[derive(Clone)]
pub struct SubAgentToolRuntime {
    pub workspace_path: PathBuf,
    pub workspace_kind: WorkspaceKind,
    pub project_id: String,
    pub parent_sess_id: String,
    pub data_home: DataHome,
    pub agent_manager: AgentManager,
    pub pfs_runtime: PfsToolRuntime,
    pub toolset: ToolSet,
}

pub fn create_subagent_tool(runtime: SubAgentToolRuntime) -> Box<dyn ToolHandler> {
    Box::new(SubAgentTool { runtime })
}

struct SubAgentTool {
    runtime: SubAgentToolRuntime,
}

#[async_trait]
impl ToolHandler for SubAgentTool {
    fn name(&self) -> &str {
        NAME
    }
    fn toolset(&self) -> &'static str {
        TOOLSET
    }
    fn schema(&self) -> ToolSchema {
        catalog_schema()
    }
    async fn execute(
        &self,
        args: Value,
        ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        let value = serde_json::to_value(self.runtime.run_once(ctx.clone(), args).await?)
            .map_err(anyhow::Error::from)?;
        Ok(ToolHandlerOutput::Json(value))
    }
    fn emoji(&self) -> &'static str {
        EMOJI
    }
}

pub(crate) fn catalog_schema() -> ToolSchema {
    ToolSchema {
        name: NAME.to_string(),
        description: subagent_help().to_string(),
        parameters: subagent_input_schema(),
        strict: None,
    }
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
            return Err(anyhow::anyhow!("subagent task must not be empty"));
        }
        let p_sess = self
            .data_home
            .open_session(self.parent_sess_id.as_str())
            .await?;
        let sess_store = p_sess.create_subsession().await?;
        let workspace = self.workspace_path.clone();
        let now = chrono::Utc::now();
        let sess = SessionData {
            id: sess_store.session_id().to_string(),
            name: task.clone(),
            agent_kind: AgentKind::Sub,
            parent_id: Some(context.agent_id.to_string()),
            current_model_id: None,
            project_id: self.project_id.clone(),
            workspace_path: workspace.as_posix_path(),
            workspace_kind: self.workspace_kind.clone(),
            session_dir: sess_store.root().as_posix_path(),
            status: Default::default(),
            extra_data: Default::default(),
            conversation_path: sess_store.conversation_db().as_posix_path(),
            latest_usage_json: None,
            created_at: now.clone(),
            updated_at: now,
        };
        crate::session::persistence::insert_with_default_resource_rules(
            self.data_home.db_pool(),
            &sess,
        )
        .await?;
        let agent_id = sess_store.session_id().to_string();
        let agent = create_agent(
            SUBAGENT_SYSTEM_PROMPT.to_string(),
            SUBAGENT_IDENTITY.to_string(),
            subagent_rules(),
            sess,
            &self.data_home,
            &self.agent_manager,
            self.toolset.clone(),
            false,
        )
        .await?;
        let handle = self.agent_manager.spawn(agent, None)?;
        let result = handle
            .send_input_and_wait(vec![UserContent::text(subagent_input(&task))])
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
