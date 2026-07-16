mod metadata;
mod prompt;

use crate::Result;
use crate::agent::AgentManager;
use crate::agent::factory::create_agent;
use crate::database::model::{AgentKind, SessionData, Table, WorkspaceKind};
use crate::storage::DataHome;
use crate::tools::pfs::PfsToolRuntime;
use crate::tools::toolset::ToolSet;
use crate::tools::utils::registry::{ToolHandlerOutput, ToolInvocationContext, ToolSpec};
use crate::utils::AsPosixPath;
use anyhow::Context;
use metadata::{SubAgentRequest, SubAgentToolResult};
use prompt::{SUBAGENT_IDENTITY, SUBAGENT_SYSTEM_PROMPT, subagent_input, subagent_rules};
use rig_core::message::UserContent;
use serde_json::{Value, json};
use std::path::PathBuf;

pub const NAME: &str = "subagent";

#[derive(Clone)]
pub struct SubAgentToolRuntime {
    pub workspace_path: PathBuf,
    pub workspace_kind: WorkspaceKind,
    pub parent_sess_id: String,
    pub data_home: DataHome,
    pub agent_manager: AgentManager,
    pub pfs_runtime: PfsToolRuntime,
    pub toolset: ToolSet,
}

pub fn create_subagent_tool(runtime: SubAgentToolRuntime) -> ToolSpec {
    ToolSpec::new_with_context(
        NAME,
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
            return Err(anyhow::anyhow!("subagent task must not be empty"));
        }
        let model_id = self.data_home.get_config().default.subagent.clone();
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
            current_model_id: model_id,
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
        let mut tools = self.toolset.create_sub_tools().await?;
        tools.remove(NAME);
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
