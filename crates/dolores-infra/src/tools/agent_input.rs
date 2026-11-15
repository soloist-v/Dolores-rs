use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::MissedTickBehavior;

use crate::database::model::{
    AgentInputOption, AgentInputQuestion, AgentInputRequestData, AgentInputRequestStatus, Table,
};
use crate::events::notify::{ServiceNotification, service_notify};
use crate::tools::core::error::ToolError;
use crate::tools::{Invocation, SideEffect, ToolExecutionMode, ToolOutput, ToolSchema};

const NAME: &str = "request_user_input";
const REQUEST_TTL: ChronoDuration = ChronoDuration::minutes(30);
const POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct AgentInputRequestStore {
    pool: SqlitePool,
    session_id: Arc<str>,
}

impl AgentInputRequestStore {
    pub fn new(pool: SqlitePool, session_id: impl Into<Arc<str>>) -> Self {
        Self {
            pool,
            session_id: session_id.into(),
        }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub async fn create(
        &self,
        run_id: &str,
        tool_call_id: &str,
        questions: Vec<AgentInputQuestion>,
    ) -> anyhow::Result<AgentInputRequestData> {
        self.create_bound(run_id, tool_call_id, "", questions).await
    }

    pub async fn create_bound(
        &self,
        run_id: &str,
        tool_call_id: &str,
        invocation_id: &str,
        questions: Vec<AgentInputQuestion>,
    ) -> anyhow::Result<AgentInputRequestData> {
        let mut request = AgentInputRequestData::new(
            self.session_id.to_string(),
            run_id,
            tool_call_id,
            questions,
            Some(Utc::now() + REQUEST_TTL),
        );
        request.invocation_id = invocation_id.to_string();
        request.upsert(&self.pool).await?;
        Ok(request)
    }

    pub async fn find(&self, id: &str) -> anyhow::Result<AgentInputRequestData> {
        AgentInputRequestData::find_optional(&self.pool, id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("agent input request not found: {id}"))
    }

    pub async fn transition(
        &self,
        id: &str,
        status: AgentInputRequestStatus,
        answer: Option<&Value>,
    ) -> anyhow::Result<AgentInputRequestData> {
        AgentInputRequestData::transition_pending(&self.pool, id, status, answer).await?;
        self.find(id).await
    }
}

pub fn create_request_user_input_tool() -> crate::tools::Tool {
    RequestUserInput.into_tool()
}

struct RequestUserInput;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestArgs {
    questions: Vec<AgentInputQuestion>,
}

impl RequestUserInput {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = {
            ToolSchema {
            name: NAME.to_string(),
            description: "Ask the user one to three short questions when their decision is required. The call waits for the answer, cancellation, or expiry. Do not include an Other option; the interface provides free-form answers.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "questions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 3,
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string", "minLength": 1, "maxLength": 64 },
                                "header": { "type": "string", "minLength": 1, "maxLength": 32 },
                                "question": { "type": "string", "minLength": 1, "maxLength": 300 },
                                "options": {
                                    "type": "array",
                                    "minItems": 2,
                                    "maxItems": 3,
                                    "items": {
                                        "type": "object",
                                        "properties": {
                                            "label": { "type": "string", "minLength": 1, "maxLength": 64 },
                                            "description": { "type": "string", "minLength": 1, "maxLength": 300 }
                                        },
                                        "required": ["label", "description"],
                                        "additionalProperties": false
                                    }
                                }
                            },
                            "required": ["id", "header", "question", "options"],
                            "additionalProperties": false
                        }
                    }
                },
                "required": ["questions"],
                "additionalProperties": false
            }),
            strict: Some(true),
        }
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "control");
        metadata.policy.mode = ToolExecutionMode::Barrier;
        metadata.policy.side_effect = SideEffect::Write;
        metadata.emoji = "?";
        metadata.policy.orchestration = true;
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for RequestUserInput {
    async fn execute(&self, arguments: Value, ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        let args: RequestArgs =
            serde_json::from_value(arguments).map_err(|error| ToolError::InvalidArgs {
                tool: NAME.to_string(),
                message: error.to_string(),
            })?;
        validate_questions(&args.questions).map_err(|message| ToolError::InvalidArgs {
            tool: NAME.to_string(),
            message,
        })?;

        let store = AgentInputRequestStore::new(
            ctx.scope.session()?.conversation_pool().clone(),
            Arc::<str>::from(ctx.agent_id.as_str()),
        );
        let request = store
            .create_bound(
                &ctx.run_id,
                &ctx.tool_call_id,
                &ctx.invocation_id,
                args.questions,
            )
            .await
            .map_err(|error| ToolError::other(error.to_string()))?;
        let _waiting = ctx
            .admission
            .as_ref()
            .map(dolores_core::agent::WorkContext::waiting_for_input);
        notify_request(&request);

        let mut interval = tokio::time::interval(POLL_INTERVAL);
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let expires_at = request
            .expires_at
            .unwrap_or_else(|| Utc::now() + REQUEST_TTL);
        let wait = (expires_at - Utc::now()).to_std().unwrap_or(Duration::ZERO);
        let deadline = tokio::time::sleep(wait);
        tokio::pin!(deadline);

        loop {
            tokio::select! {
                _ = interval.tick() => {
                    let current = store.find(&request.id).await
                        .map_err(|error| ToolError::other(error.to_string()))?;
                    if current.status.is_terminal() {
                        return request_result(current);
                    }
                }
                _ = wait_for_stop(ctx.stop_requested.as_ref()) => {
                    let current = store.transition(
                        &request.id,
                        AgentInputRequestStatus::Canceled,
                        None,
                    ).await.map_err(|error| ToolError::other(error.to_string()))?;
                    notify_request(&current);
                    return request_result(current);
                }
                _ = &mut deadline => {
                    let current = store.transition(
                        &request.id,
                        AgentInputRequestStatus::Expired,
                        None,
                    ).await.map_err(|error| ToolError::other(error.to_string()))?;
                    notify_request(&current);
                    return request_result(current);
                }
            }
        }
    }
}

async fn wait_for_stop(token: Option<&tokio_util::sync::CancellationToken>) {
    match token {
        Some(token) => token.cancelled().await,
        None => std::future::pending().await,
    }
}

fn notify_request(request: &AgentInputRequestData) {
    service_notify(ServiceNotification::agent_input_request_changed(
        &request.session_id,
        &request.id,
    ));
}

fn request_result(request: AgentInputRequestData) -> Result<ToolOutput, ToolError> {
    Ok(ToolOutput::Json(json!({
        "request_id": request.id,
        "status": request.status,
        "answers": request.answer,
    })))
}

pub fn validate_questions(questions: &[AgentInputQuestion]) -> Result<(), String> {
    if !(1..=3).contains(&questions.len()) {
        return Err("questions must contain between one and three items".to_string());
    }
    let mut ids = HashSet::new();
    for question in questions {
        validate_text("question id", &question.id, 64)?;
        if !question
            .id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(format!(
                "question id must contain only ASCII letters, digits, or underscores: {}",
                question.id
            ));
        }
        if !ids.insert(question.id.as_str()) {
            return Err(format!("duplicate question id: {}", question.id));
        }
        validate_text("question header", &question.header, 32)?;
        validate_text("question", &question.question, 300)?;
        if !(2..=3).contains(&question.options.len()) {
            return Err(format!(
                "question {} must contain two or three options",
                question.id
            ));
        }
        let mut labels = HashSet::new();
        for option in &question.options {
            validate_option(question, option, &mut labels)?;
        }
    }
    Ok(())
}

fn validate_option<'a>(
    question: &AgentInputQuestion,
    option: &'a AgentInputOption,
    labels: &mut HashSet<&'a str>,
) -> Result<(), String> {
    validate_text("option label", &option.label, 64)?;
    validate_text("option description", &option.description, 300)?;
    if !labels.insert(option.label.as_str()) {
        return Err(format!(
            "question {} contains duplicate option label: {}",
            question.id, option.label
        ));
    }
    Ok(())
}

fn validate_text(name: &str, value: &str, max_chars: usize) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{name} must not be empty"));
    }
    if trimmed.chars().count() > max_chars {
        return Err(format!("{name} must be at most {max_chars} characters"));
    }
    Ok(())
}

pub fn validate_answer(questions: &[AgentInputQuestion], answer: &Value) -> Result<Value, String> {
    let object = answer
        .as_object()
        .ok_or_else(|| "answer must be an object keyed by question id".to_string())?;
    if object.len() != questions.len() {
        return Err("answer must contain exactly one response for every question".to_string());
    }
    let expected: HashSet<&str> = questions
        .iter()
        .map(|question| question.id.as_str())
        .collect();
    if let Some(key) = object.keys().find(|key| !expected.contains(key.as_str())) {
        return Err(format!("answer contains an unknown question id: {key}"));
    }
    let mut normalized = Map::new();
    for question in questions {
        let response = object
            .get(&question.id)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("answer for {} must be a string", question.id))?
            .trim();
        if response.is_empty() {
            return Err(format!("answer for {} must not be empty", question.id));
        }
        if response.chars().count() > 2_000 {
            return Err(format!(
                "answer for {} must be at most 2000 characters",
                question.id
            ));
        }
        normalized.insert(question.id.clone(), Value::String(response.to_string()));
    }
    Ok(Value::Object(normalized))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::crud::open_sqlite_pool;

    fn questions() -> Vec<AgentInputQuestion> {
        vec![AgentInputQuestion {
            id: "mode".to_string(),
            header: "Migration".to_string(),
            question: "How should records be migrated?".to_string(),
            options: vec![
                AgentInputOption {
                    label: "In place".to_string(),
                    description: "Update current rows.".to_string(),
                },
                AgentInputOption {
                    label: "On access".to_string(),
                    description: "Update rows when read.".to_string(),
                },
            ],
        }]
    }

    #[test]
    fn answer_accepts_a_choice_or_free_form_text() {
        let answer = validate_answer(&questions(), &json!({"mode": " custom choice "})).unwrap();
        assert_eq!(answer, json!({"mode": "custom choice"}));
    }

    #[tokio::test]
    async fn terminal_transition_has_a_single_winner() {
        let temp = tempfile::tempdir().unwrap();
        let pool = open_sqlite_pool(&temp.path().join("session.db"))
            .await
            .unwrap();
        AgentInputRequestData::create_schema(&pool).await.unwrap();
        let store = AgentInputRequestStore::new(pool, Arc::<str>::from("session-1"));
        let request = store.create("run-1", "call-1", questions()).await.unwrap();

        let answer = json!({"mode": "In place"});
        let first = AgentInputRequestData::transition_pending(
            store.pool(),
            &request.id,
            AgentInputRequestStatus::Answered,
            Some(&answer),
        )
        .await
        .unwrap();
        let second = AgentInputRequestData::transition_pending(
            store.pool(),
            &request.id,
            AgentInputRequestStatus::Canceled,
            None,
        )
        .await
        .unwrap();

        assert!(first);
        assert!(!second);
        assert_eq!(
            store.find(&request.id).await.unwrap().status,
            AgentInputRequestStatus::Answered
        );
    }
}
