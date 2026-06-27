mod metadata;
mod prompt;

use crate::agent::{
    AgentFactory, AgentLogRef, AgentLogger, AgentManager, AgentRuntimeConfig, AutonomousAgent,
};
use crate::storage::{PrivateDir, RunLog, SessionStore};
use crate::tools::utils::registry::{ToolHandlerOutput, ToolInvocationContext, ToolSpec};
use crate::{Error, Result};
use anyhow::Context;
use metadata::{
    SubAgentRequest, SubAgentToolResult, child_id_from_metadata, conversation_path_from_metadata,
    display_path, session_db_path_from_metadata, subagent_metadata_from_context, summarize_task,
};
use prompt::{SUBAGENT_IDENTITY, SUBAGENT_SYSTEM_PROMPT, subagent_input, subagent_rules};
use rig_core::OneOrMany;
use rig_core::message::UserContent;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const SUBAGENT_TOOL_NAME: &str = "subagent";

#[derive(Clone)]
struct SubAgentToolRuntime {
    manager: AgentManager,
    base_config: AgentRuntimeConfig,
}

pub fn create_subagent_tool(base_config: AgentRuntimeConfig, manager: AgentManager) -> ToolSpec {
    let runtime = SubAgentToolRuntime {
        manager,
        base_config,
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

        let metadata = subagent_metadata_from_context(&context);
        context.update_metadata(metadata.clone()).await?;
        let child_id = child_id_from_metadata(&metadata)
            .unwrap_or_else(|| format!("subagent-{}", Uuid::new_v4().simple()));
        let session_db_path = session_db_path_from_metadata(&metadata);
        let conversation_path = conversation_path_from_metadata(&metadata);

        let PreparedSubAgent {
            agent,
            run_log,
            agent_logger,
            run_id,
        } = self
            .prepare_subagent(
                child_id,
                summarize_task(&task),
                session_db_path,
                conversation_path,
            )
            .await?;
        let handle = self.manager.spawn(agent)?;
        let log_ref = handle.log_ref().clone();
        let result = handle
            .send_input_and_wait(OneOrMany::one(UserContent::text(subagent_input(&task))))
            .await;
        agent_logger.clear_active_run(&run_id);
        run_log.flush().await;
        let _ = handle.stop().await;
        let result = result?;
        Ok(SubAgentToolResult {
            child_id: log_ref.id,
            status: result.status,
            task,
            final_answer: result.final_answer,
            session_db_path: display_path(log_ref.session_db_path),
            conversation_path: display_path(log_ref.conversation_path),
        })
    }

    async fn prepare_subagent(
        &self,
        child_id: String,
        task_summary: String,
        session_db_path: Option<PathBuf>,
        conversation_path: Option<PathBuf>,
    ) -> Result<PreparedSubAgent> {
        let child_root = child_root(&self.base_config, &child_id, session_db_path.as_deref());
        tokio::fs::create_dir_all(&child_root)
            .await
            .with_context(|| {
                format!(
                    "failed to create child agent directory {}",
                    child_root.display()
                )
            })?;
        let session_db_path = session_db_path.unwrap_or_else(|| child_root.join("session.sqlite"));
        let conversation_path =
            conversation_path.unwrap_or_else(|| child_root.join("conversation.jsonl"));
        let session_store = SessionStore::create(child_root.clone())
            .await
            .context("failed to create child agent session store")?;
        let run_log = RunLog::init(&session_db_path)
            .await
            .context("failed to create child agent run log")?;
        run_log.start_session(&child_id, task_summary, &child_id, 0);

        let run_id = Uuid::new_v4().simple().to_string();
        let agent_logger = AgentLogger::new(
            AgentLogRef {
                id: child_id.clone(),
                session_db_path: session_db_path.clone(),
                conversation_path: conversation_path.clone(),
            },
            run_log.clone(),
            child_id.clone(),
        );
        agent_logger.set_active_run(run_id.clone(), 0, 0, "subagent");

        let private_dir = PrivateDir::create(child_root.join("private"))
            .await
            .context("failed to create child agent private dir")?;
        let mut child_config = self.base_config.clone();
        child_config.tool_registry_builder = child_config
            .tool_registry_builder
            .clone()
            .without_tool(SUBAGENT_TOOL_NAME);
        child_config.private_dir = private_dir;
        child_config.agent_id = child_id.clone();
        child_config.private_dir_id = child_id;
        child_config.session_store = session_store;
        child_config.session_db_path = session_db_path;
        child_config.conversation_path = conversation_path;
        child_config.agent_logger = agent_logger.clone();

        let child_factory = AgentFactory::create(child_config).await?;
        let context = child_factory.create_context(
            SUBAGENT_SYSTEM_PROMPT,
            SUBAGENT_IDENTITY,
            subagent_rules(),
        );
        let agent = child_factory.create_autonomous_agent(context).await?;
        Ok(PreparedSubAgent {
            agent,
            run_log,
            agent_logger,
            run_id,
        })
    }
}

struct PreparedSubAgent {
    agent: AutonomousAgent,
    run_log: RunLog,
    agent_logger: AgentLogger,
    run_id: String,
}

fn child_root(config: &AgentRuntimeConfig, id: &str, session_db_path: Option<&Path>) -> PathBuf {
    session_db_path
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| config.private_dir.root.join("subagents").join(id))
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
