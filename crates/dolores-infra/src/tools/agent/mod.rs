//! The shared tool has no caller state. Each invocation receives its authority
//! from the core WorkContext and its model binding from the frozen model step.
mod factory;
#[cfg(test)]
mod tests;
use crate::{
    agent::manager::WeakAgentManager,
    database::model::WorkspaceKind,
    storage::DataHome,
    tools::{Invocation, ToolError, ToolOutput, ToolSchema},
};
use dolores_core::agent::cooperation::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};

pub const NAME: &str = "agent";
pub(crate) const TOOLSET: &str = "agent";
pub(crate) const EMOJI: &str = "🧠";

#[derive(Clone)]
pub struct AgentToolRuntime {
    pub workspace_path: PathBuf,
    pub workspace_kind: WorkspaceKind,
    pub project_id: String,
    pub data_home: DataHome,
    pub agent_manager: WeakAgentManager,
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    List {
        #[serde(default)]
        include_closed: bool,
        cursor: Option<String>,
    },
    Spawn {
        task: String,
        title: Option<String>,
    },
    Send {
        agent_id: String,
        message: String,
        run_id: Option<String>,
        in_reply_to: Option<String>,
    },
    Wait {
        #[serde(default)]
        agent_ids: Vec<String>,
        #[serde(default)]
        run_ids: Vec<String>,
        #[serde(default)]
        until: WaitUntil,
        timeout_ms: Option<u64>,
    },
    Close {
        agent_id: String,
    },
}
pub fn create_agent_tool(runtime: AgentToolRuntime) -> crate::tools::Tool {
    let mut metadata = crate::tools::ToolMetadata::new(catalog_schema(), TOOLSET);
    metadata.emoji = EMOJI;
    metadata.policy.orchestration = true;
    crate::tools::Tool::client(metadata, AgentTool { runtime })
}
struct AgentTool {
    runtime: AgentToolRuntime,
}
#[async_trait::async_trait]
impl crate::tools::ToolExecutor for AgentTool {
    async fn execute(&self, args: Value, ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        let action: Action = serde_json::from_value(args).map_err(anyhow::Error::from)?;
        let caller = ctx.admission.as_ref().ok_or_else(|| {
            anyhow::anyhow!("agent tool requires an admitted runtime work context")
        })?;
        let scope = caller.agents().map_err(anyhow::Error::from)?;
        let value = match action {
            Action::List {
                include_closed,
                cursor,
            } => serde_json::to_value(
                scope
                    .list(caller, include_closed, cursor.as_deref())
                    .await
                    .map_err(anyhow::Error::from)?,
            ),
            Action::Spawn { task, title } => {
                let factory = Arc::new(factory::HostChildFactory::new(
                    self.runtime.clone(),
                    ctx.clone(),
                )?);
                serde_json::to_value(
                    scope
                        .spawn(caller, SpawnRequest { task, title }, factory)
                        .await
                        .map_err(anyhow::Error::from)?,
                )
            }
            Action::Send {
                agent_id,
                message,
                run_id,
                in_reply_to,
            } => serde_json::to_value(
                scope
                    .send(
                        caller,
                        SendRequest {
                            agent_id,
                            message,
                            run_id,
                            in_reply_to,
                        },
                    )
                    .await
                    .map_err(anyhow::Error::from)?,
            ),
            Action::Close { agent_id } => serde_json::to_value(
                scope
                    .close(caller, &agent_id)
                    .await
                    .map_err(anyhow::Error::from)?,
            ),
            Action::Wait {
                agent_ids,
                run_ids,
                until,
                timeout_ms,
            } => {
                let result = scope
                    .wait(
                        caller,
                        WaitRequest {
                            agent_ids,
                            run_ids,
                            until,
                            timeout_ms,
                        },
                    )
                    .await
                    .map_err(anyhow::Error::from)?;
                return wait_output(result);
            }
        }
        .map_err(anyhow::Error::from)?;
        Ok(ToolOutput::Json(value))
    }
}

pub(crate) fn catalog_schema() -> ToolSchema {
    ToolSchema{name:NAME.into(),description:"Coordinate agents within the current task tree. list returns ids, titles, formal task summaries and live state. spawn starts a child asynchronously with the same tool instances and frozen model binding; it returns immediately. send delivers a cooperation message (not a user instruction) to another member, including siblings or parent; acceptance does not mean it was read. Idle children resume automatically. wait observes descendant runs or your own inbox, defaults to 30 seconds (maximum 60), and wakes when messages arrive without canceling children. Returned answers include text and images. close requests shutdown of a descendant subtree; it does not wait for closure. A child stays idle between runs until explicitly closed or its root task ends. Do not poll or wait for ancestors or siblings; send them a message and wait for your own inbox instead.".into(),parameters:json!({
        "type":"object","properties":{
            "action":{"type":"string","enum":["list","spawn","send","wait","close"]},
            "task":{"type":"string","description":"Required for spawn: focused task; delegation is not a new user instruction."},
            "title":{"type":"string"},"agent_id":{"type":"string","description":"Required for send or close."},
            "message":{"type":"string","maxLength":65536,"description":"Required for send."},
            "run_id":{"type":"string","description":"Optional send target; a closed run rejects late delivery."},
            "in_reply_to":{"type":"string"},"include_closed":{"type":"boolean","default":false},"cursor":{"type":"string"},
            "agent_ids":{"type":"array","items":{"type":"string"}},"run_ids":{"type":"array","items":{"type":"string"}},
            "until":{"type":"string","enum":["run_finished","closed"],"default":"run_finished"},
            "timeout_ms":{"type":"integer","minimum":0,"maximum":60000}
        },"required":["action"],"additionalProperties":false
    }),strict:None}
}

fn wait_output(result: WaitResult) -> Result<ToolOutput, ToolError> {
    let mut content=vec![rig_core::message::ToolResultContent::text(serde_json::to_string(&json!({"reason":result.reason,"agents":result.agents,"results":result.results.iter().map(|r|json!({"agent_id":r.agent_id,"run_id":r.outcome.run_id,"intent":r.outcome.resolution(),"answer_message_ids":r.outcome.answer_message_ids})).collect::<Vec<_>>()})).map_err(anyhow::Error::from)?)];
    for result in result.results {
        content.push(rig_core::message::ToolResultContent::text(format!(
            "Agent {} / run {}",
            result.agent_id, result.outcome.run_id
        )));
        for record in result.messages {
            if let rig_core::message::Message::Assistant(message) = record.message {
                for part in message.content {
                    match part {
                        rig_core::message::AssistantContent::Text(t) => {
                            content.push(rig_core::message::ToolResultContent::Text(t))
                        }
                        rig_core::message::AssistantContent::Image(i) => {
                            content.push(rig_core::message::ToolResultContent::Image(i))
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(ToolOutput::Content(content))
}
