//! Reconcile an abandoned controller after acquiring the OS ownership lock.
//! External work is inspected or marked unknown; it is never replayed here.
use crate::storage::SessionStore;
use dolores_core::agent::{journal::*, *};
use rig_core::message::{
    AssistantContent, Message, Text, ToolCall, ToolResult, ToolResultContent, UserContent,
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(super) async fn restore(
    commits: &[CommitReceipt],
    session: &SessionStore,
    mut restored: RestoredAgent,
) -> Result<(RestoredAgent, Vec<Fact>)> {
    let mut runs = BTreeMap::new();
    let mut intents = HashMap::new();
    let mut steps = HashMap::<String, usize>::new();
    let mut inputs = HashMap::new();
    let mut work = HashMap::new();
    let mut settled = vec![];
    let mut consumed = HashSet::new();
    let mut policy_proposals = HashMap::<String, String>::new();
    let mut approved_proposals = HashSet::new();
    for commit in commits {
        for fact in &commit.facts {
            match fact {
                Fact::RunQueued { run_id } => {
                    runs.insert(run_id.clone(), false);
                }
                Fact::RunFinished { outcome } => {
                    runs.insert(outcome.run_id.clone(), true);
                }
                Fact::StopRecorded { run_id, intent } => {
                    intents.entry(run_id.clone()).or_insert(intent.clone());
                }
                Fact::StepPlanned { run_id, step, .. } => {
                    steps.insert(run_id.clone(), step + 1);
                }
                Fact::InputAccepted { receipt, .. } => {
                    inputs.insert(receipt.input_id.clone(), receipt.run_id.clone());
                }
                Fact::InputsApplied {
                    inputs: applied, ..
                }
                | Fact::InputsNotApplied {
                    inputs: applied, ..
                } => {
                    for id in applied {
                        inputs.remove(id);
                    }
                }
                Fact::WorkPlanned {
                    run_id,
                    work_id,
                    kind,
                    input,
                    ..
                } => {
                    if kind == "policy" {
                        if let Some(id) = input["proposal_message"].as_str() {
                            policy_proposals.insert(work_id.clone(), id.to_string());
                        }
                    }
                    work.insert(work_id.clone(), run_id.clone());
                }
                Fact::WorkSettled {
                    work_id,
                    run_id,
                    observation,
                    ..
                } => {
                    if let Some(proposal) = policy_proposals.get(work_id) {
                        if matches!(
                            serde_json::from_value::<PolicyDecision>(observation.clone()),
                            Ok(PolicyDecision::Proceed | PolicyDecision::Limit(_))
                        ) {
                            approved_proposals.insert(proposal.clone());
                        }
                    }
                    work.remove(work_id);
                    settled.push((run_id.clone(), work_id.clone(), observation.clone()));
                }
                Fact::MessagesApplied { messages, .. } => {
                    for message in messages {
                        if let Some(id) = message
                            .metadata
                            .get("runtime_work_id")
                            .and_then(serde_json::Value::as_str)
                        {
                            consumed.insert(id.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut recovery = vec![];
    for (run, finished) in runs {
        if finished {
            continue;
        }
        let pending = inputs
            .iter()
            .filter(|(_, r)| **r == run)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        if !pending.is_empty() {
            recovery.push(Fact::InputsNotApplied {
                run_id: run.clone(),
                inputs: pending,
                reason: "process_lost".into(),
            });
        }
        let mut unknown = work
            .iter()
            .filter(|(_, r)| **r == run)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        let mut unconsumed = vec![];
        let mut final_answer = String::new();
        let mut answer_message_ids = vec![];
        let mut preview_settled = HashSet::new();
        for (work_id, _) in work.iter().filter(|(_, r)| **r == run) {
            if let Some(record) =
                crate::storage::conversation::preview::abandoned(session.read_pool(), work_id)
                    .await
                    .map_err(|e| RuntimeError::new("journal", e.to_string()))?
            {
                let mut error =
                    RuntimeError::new("process_lost", "response interrupted before settlement");
                error.observations.push(record.clone());
                recovery.push(Fact::WorkSettled {
                    run_id: run.clone(),
                    work_id: work_id.clone(),
                    error: Some("process_lost".into()),
                    observation: serde_json::to_value(error)
                        .map_err(|e| RuntimeError::new("journal", e.to_string()))?,
                });
                preview_settled.insert(work_id.clone());
                unconsumed.push(record);
            }
        }
        for (work_run, work_id, observation) in &settled {
            if work_run != &run {
                continue;
            }
            if let Ok(model) = serde_json::from_value::<ModelObservation>(observation.clone()) {
                final_answer = model.final_answer();
                answer_message_ids = if matches!(model.decision(), ModelDecision::Complete)
                    && approved_proposals.contains(&model.message().id)
                {
                    vec![model.message().id.clone()]
                } else {
                    vec![]
                };
                if !consumed.contains(work_id) {
                    // Calls still need correlated prevented results. Answer-only
                    // proposals require an acknowledged host policy before adoption.
                    if model.calls().next().is_some()
                        || approved_proposals.contains(&model.message().id)
                    {
                        unconsumed.push(model.into_message());
                    }
                }
            } else if let Ok(tool) = serde_json::from_value::<ToolObservation>(observation.clone())
            {
                unknown.extend(tool.unknown_effects);
                if !consumed.contains(work_id) {
                    unconsumed.extend(tool.messages);
                }
            } else if let Ok(error) = serde_json::from_value::<RuntimeError>(observation.clone()) {
                unknown.extend(error.unknown_effects);
                if !consumed.contains(work_id) {
                    unconsumed.extend(error.observations);
                }
            }
        }
        // Every client tool call must have exactly one correlated result before a
        // later Run compiles this history, even after loss between settle/apply.
        let mut awaiting: Vec<(ToolCall, Option<String>, CallRef)> = vec![];
        for entry in restored.messages.iter().chain(unconsumed.iter()) {
            match &entry.message {
                Message::Assistant(assistant) => {
                    if assistant.stop.as_ref().is_some_and(|s| s.is_failure())
                        || entry
                            .metadata
                            .pointer("/protocol/invalid")
                            .and_then(serde_json::Value::as_bool)
                            == Some(true)
                    {
                        continue;
                    }
                    for (index, content) in assistant.content.iter().enumerate() {
                        if let AssistantContent::ToolCall(call) = content {
                            awaiting.push((
                                call.clone(),
                                entry
                                    .metadata
                                    .pointer("/protocol/request_id")
                                    .and_then(serde_json::Value::as_str)
                                    .map(str::to_owned),
                                CallRef {
                                    message_id: entry.id.clone(),
                                    content_index: index,
                                },
                            ));
                        }
                    }
                }
                Message::User { content } => {
                    for content in content {
                        if let UserContent::ToolResult(result) = content {
                            if let Some(call_ref) = entry
                                .metadata
                                .get("call_ref")
                                .and_then(|v| serde_json::from_value::<CallRef>(v.clone()).ok())
                            {
                                awaiting.retain(|(_, _, reference)| *reference != call_ref);
                            } else {
                                awaiting.retain(|(call, _, _)| call.id != result.call);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for (call, request_id, call_ref) in awaiting {
            let actual = if let Some(request_id) = request_id {
                crate::database::model::ToolInvocationData::find_for_call(
                    session.conversation_pool(),
                    &request_id,
                    &call.id.to_string(),
                )
                .await
                .map_err(|e| RuntimeError::new("journal", e.to_string()))?
            } else {
                None
            };
            let (content, is_error) = match actual {
                Some(record) => match record.outcome {
                    Ok(output) => (output.result(), false),
                    Err(error) => (vec![ToolResultContent::Text(Text::new(error))], true),
                },
                None => {
                    let admitted:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM work_call_index WHERE call_message_id=? AND call_content_index=?)").bind(&call_ref.message_id).bind(call_ref.content_index as i64).fetch_one(session.read_pool()).await.map_err(|e|RuntimeError::new("journal",e.to_string()))?;
                    let explanation = if admitted {
                        unknown.push(format!("tool_call:{}", call.id));
                        "The process exited before this admitted call's result was committed. It was not replayed; its external outcome is unconfirmed."
                    } else {
                        "The process exited before this call was admitted. It was not executed and was not replayed."
                    };
                    (vec![ToolResultContent::Text(Text::new(explanation))], true)
                }
            };
            let mut message = RecordedMessage::from(Message::User {
                content: vec![UserContent::ToolResult(ToolResult {
                    call: call.id,
                    name: call.function.name,
                    content,
                    is_error,
                })],
            });
            message.metadata = serde_json::json!({"process_lost":true,"is_end":true,"tool_execution":{"ok":!is_error},"call_ref":call_ref});
            unconsumed.push(message);
        }
        if !unconsumed.is_empty() {
            unconsumed = order_tool_messages(unconsumed);
            for message in &mut unconsumed {
                message.final_response = false;
                if !message.metadata.is_object() {
                    message.metadata = serde_json::json!({});
                }
                message.metadata["process_lost"] = serde_json::json!(true);
            }
            restored.version += 1;
            recovery.push(Fact::MessagesApplied {
                run_id: run.clone(),
                version: restored.version,
                messages: unconsumed.clone(),
                reset: false,
            });
            restored.messages.extend(unconsumed);
        }
        let intent = intents
            .get(&run)
            .cloned()
            .unwrap_or(EndIntent::Interrupted(StopReason::ProcessLost));
        if !intents.contains_key(&run) {
            recovery.push(Fact::StopRecorded {
                run_id: run.clone(),
                intent: intent.clone(),
            });
        }
        for (id, _) in work.iter().filter(|(_, r)| **r == run) {
            if preview_settled.contains(id) {
                continue;
            }
            recovery.push(Fact::WorkSettled {
                run_id: run.clone(),
                work_id: id.clone(),
                error: Some("process_lost".into()),
                observation: serde_json::json!({"unknown_effect":id}),
            });
        }
        unknown.sort();
        unknown.dedup();
        let cleanup_errors = if matches!(intent, EndIntent::Completed) && !unknown.is_empty() {
            vec!["process lost before required work was confirmed".into()]
        } else {
            vec![]
        };
        if !matches!(intent, EndIntent::Completed) {
            final_answer.clear();
            answer_message_ids.clear();
        }
        recovery.push(Fact::RunFinished {
            outcome: RunOutcome {
                answer_message_ids: vec![],
                run_id: run.clone(),
                intent,
                final_answer,
                steps: steps.get(&run).copied().unwrap_or(0),
                cleanup_errors,
                unknown_effects: unknown,
            },
        });
    }
    Ok((restored, recovery))
}
