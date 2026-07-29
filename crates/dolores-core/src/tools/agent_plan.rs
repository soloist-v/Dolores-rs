use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::database::model::{AgentPlanData, AgentPlanItem, AgentPlanItemStatus};
use crate::service::notify::{ServiceNotification, service_notify};
use crate::tools::core::error::ToolError;
use crate::tools::{SideEffect, ToolHandler, ToolHandlerOutput, ToolInvocationContext, ToolSchema};

const NAME: &str = "update_plan";

pub fn create_update_plan_tool(
    pool: SqlitePool,
    session_id: impl Into<String>,
) -> Box<dyn ToolHandler> {
    Box::new(UpdatePlan {
        pool,
        session_id: session_id.into(),
    })
}

struct UpdatePlan {
    pool: SqlitePool,
    session_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdatePlanArgs {
    #[serde(default)]
    explanation: Option<String>,
    plan: Vec<AgentPlanItem>,
}

#[async_trait]
impl ToolHandler for UpdatePlan {
    fn name(&self) -> &str {
        NAME
    }
    fn toolset(&self) -> &'static str {
        "control"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: NAME.to_string(),
            description: "Replace the current durable execution plan. Keep steps concise, mark completed work promptly, and keep at most one step in progress.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "explanation": { "type": ["string", "null"] },
                    "plan": {
                        "type": "array", "maxItems": 50,
                        "items": {
                            "type": "object",
                            "properties": {
                                "step": { "type": "string", "minLength": 1 },
                                "status": { "type": "string", "enum": ["pending", "in_progress", "completed"] }
                            },
                            "required": ["step", "status"], "additionalProperties": false
                        }
                    }
                },
                "required": ["plan"], "additionalProperties": false
            }),
            strict: Some(true),
        }
    }

    async fn execute(
        &self,
        arguments: Value,
        ctx: &ToolInvocationContext,
    ) -> Result<ToolHandlerOutput, ToolError> {
        let mut args: UpdatePlanArgs =
            serde_json::from_value(arguments).map_err(|error| ToolError::InvalidArgs {
                tool: NAME.to_string(),
                message: error.to_string(),
            })?;
        normalize_and_validate(&mut args).map_err(|message| ToolError::InvalidArgs {
            tool: NAME.to_string(),
            message,
        })?;
        let snapshot = AgentPlanData::replace(
            &self.pool,
            &self.session_id,
            &ctx.run_id,
            args.explanation.as_deref(),
            &args.plan,
        )
        .await
        .map_err(|error| ToolError::other(error.to_string()))?;
        service_notify(ServiceNotification::agent_plan_changed(
            &self.session_id,
            &snapshot.run_id,
            snapshot.version,
        ));
        Ok(ToolHandlerOutput::Json(
            serde_json::to_value(snapshot).map_err(|error| ToolError::other(error.to_string()))?,
        ))
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::Write
    }
    fn emoji(&self) -> &'static str {
        "#"
    }
}

fn normalize_and_validate(args: &mut UpdatePlanArgs) -> Result<(), String> {
    if args.plan.len() > 50 {
        return Err("plan must contain at most 50 items".to_string());
    }
    if let Some(explanation) = args.explanation.as_mut() {
        *explanation = normalize_whitespace(explanation);
        if explanation.is_empty() {
            args.explanation = None;
        } else if explanation.chars().count() > 2_000 {
            return Err("explanation must be at most 2000 characters".to_string());
        }
    }
    let mut in_progress = 0;
    for item in &mut args.plan {
        item.step = normalize_whitespace(&item.step);
        if item.step.is_empty() {
            return Err("plan steps must not be empty".to_string());
        }
        if item.step.chars().count() > 500 {
            return Err("plan steps must be at most 500 characters".to_string());
        }
        if item.status == AgentPlanItemStatus::InProgress {
            in_progress += 1;
        }
    }
    if in_progress > 1 {
        return Err("at most one plan item may be in_progress".to_string());
    }
    Ok(())
}

fn normalize_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;
    use crate::database::model::Table;

    #[tokio::test]
    async fn replacement_increments_version_and_persists_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("session.db"))
            .await
            .unwrap();
        AgentPlanData::create_schema(&pool).await.unwrap();
        let items = vec![AgentPlanItem {
            step: "Inspect".to_string(),
            status: AgentPlanItemStatus::InProgress,
        }];
        let first = AgentPlanData::replace(&pool, "session-1", "run-1", None, &items)
            .await
            .unwrap();
        let second = AgentPlanData::replace(&pool, "session-1", "run-2", Some("Updated"), &items)
            .await
            .unwrap();
        assert_eq!(first.version, 1);
        assert_eq!(second.version, 2);
        assert_eq!(first.run_id, "run-1");
        assert_eq!(second.run_id, "run-2");
        assert_eq!(
            AgentPlanData::find_optional(&pool, "session-1")
                .await
                .unwrap(),
            Some(second)
        );
    }
}
