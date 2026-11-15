//! Single context writer, step scheduling and supervised work settlement.
use super::{control::*, journal::*, ports::*, *};
use futures_util::{FutureExt, future::join_all};
use rig_core::message::{Message, ToolCall};
use std::panic::AssertUnwindSafe;

async fn apply_messages(
    journal: &dyn AgentJournal,
    run: &str,
    messages: &mut Vec<RecordedMessage>,
    version: &mut u64,
    mut batch: Vec<RecordedMessage>,
    reset: bool,
) {
    if batch.is_empty() && !reset {
        return;
    }
    if reset
        && !matches!(
            batch.first().map(|m| &m.message),
            Some(Message::System { .. })
        )
    {
        let mut seed = messages
            .iter()
            .take_while(|m| matches!(m.message, Message::System { .. }))
            .cloned()
            .collect::<Vec<_>>();
        seed.append(&mut batch);
        batch = seed;
    }
    *version += 1;
    commit_confirmed(
        journal,
        &new_id(),
        vec![Fact::MessagesApplied {
            run_id: run.into(),
            version: *version,
            messages: batch.clone(),
            reset,
        }],
    )
    .await;
    if reset {
        messages.clear();
    }
    messages.extend(batch);
}

async fn apply_inbox(run: &RunHandle, messages: &mut Vec<RecordedMessage>, version: &mut u64) {
    run.control.wait_intake().await;
    let inputs = {
        let mut gate = run.control.gate.lock().unwrap();
        if gate.intent.is_some() {
            return;
        }
        gate.adopting_inputs = gate.inbox.len();
        gate.adopting_watermark = gate
            .inbox
            .last_key_value()
            .map(|(sequence, _)| *sequence)
            .unwrap_or(gate.adopting_watermark);
        std::mem::take(&mut gate.inbox)
            .into_values()
            .collect::<Vec<_>>()
    };
    if inputs.is_empty() {
        return;
    }
    *version += 1;
    let batch = inputs
        .iter()
        .filter(|input| !matches!(&input.message, Message::User { content } if content.is_empty()))
        .map(|input| {
            let mut message = RecordedMessage::from(input.message.clone());
            message.id = input.receipt.input_id.clone();
            message.metadata = serde_json::json!({
                "runtime_input_id": input.receipt.input_id,
                "input_origin": input.receipt.origin,
                "input_effect": input.receipt.effect,
            });
            message
        })
        .collect::<Vec<_>>();
    commit_confirmed(
        run.control.journal.as_ref(),
        &new_id(),
        vec![
            Fact::InputsApplied {
                run_id: run.id().into(),
                inputs: inputs.iter().map(|i| i.receipt.input_id.clone()).collect(),
                version: *version,
            },
            Fact::MessagesApplied {
                run_id: run.id().into(),
                version: *version,
                messages: batch.clone(),
                reset: false,
            },
        ],
    )
    .await;
    messages.extend(batch);
    {
        let mut gate = run.control.gate.lock().unwrap();
        gate.watermark = inputs.last().unwrap().receipt.sequence;
        gate.adopting_inputs = 0;
    }
    run.control.publish();
}

fn has_pending(run: &RunHandle) -> bool {
    let gate = run.control.gate.lock().unwrap();
    gate.intake > 0 || !gate.inbox.is_empty()
}
fn has_intent(run: &RunHandle) -> bool {
    run.control.gate.lock().unwrap().intent.is_some()
}

async fn work<T: serde::Serialize + RecordWork>(
    agent: &str,
    run: &RunHandle,
    step: usize,
    kind: &str,
    input: serde_json::Value,
    execute: impl AsyncFnOnce(WorkContext) -> Result<T>,
) -> Result<T> {
    if let Some(scope) = run.control.scope.get() {
        scope.charge_work()?;
    }
    let (watermark, cancellation) = {
        let mut gate = run.control.gate.lock().unwrap();
        gate.active_work += 1;
        (gate.watermark, gate.step_cancel.clone())
    };
    let work_id = new_id();
    commit_confirmed(
        run.control.journal.as_ref(),
        &format!("work:{work_id}"),
        vec![Fact::WorkPlanned {
            run_id: run.id().into(),
            work_id: work_id.clone(),
            step,
            kind: kind.into(),
            input,
        }],
    )
    .await;
    run.control.publish();
    let context = WorkContext {
        agent_id: agent.into(),
        run_id: run.id().into(),
        work_id: work_id.clone(),
        step,
        input_watermark: watermark,
        cancellation,
        control: run.control.clone(),
    };
    let mut result = AssertUnwindSafe(execute(context))
        .catch_unwind()
        .await
        .unwrap_or_else(|_| Err(RuntimeError::new("driver_panic", "work driver panicked")));
    match &mut result {
        Ok(value) => value.record_work(&work_id),
        Err(error) => {
            for message in &mut error.observations {
                stamp(message, &work_id);
            }
        }
    }
    commit_confirmed(
        run.control.journal.as_ref(),
        &format!("settle:{work_id}"),
        vec![Fact::WorkSettled {
            run_id: run.id().into(),
            work_id,
            error: result.as_ref().err().map(ToString::to_string),
            observation: match &result {
                Ok(value) => serde_json::to_value(value).unwrap_or_default(),
                Err(error) => serde_json::to_value(error).unwrap_or_default(),
            },
        }],
    )
    .await;
    run.control.gate.lock().unwrap().active_work -= 1;
    run.control.publish();
    if let Some(scope) = run.control.scope.get() {
        scope.notify();
    }
    result
}

pub(super) async fn run_controller(
    agent: &str,
    bindings: &RootBindings,
    run: &RunHandle,
    limits: RunLimits,
    messages: &mut Vec<RecordedMessage>,
    version: &mut u64,
) {
    let mut steps = 0;
    let mut final_answer = String::new();
    let mut answer_message_ids = vec![];
    let mut unknown = vec![];
    let mut continuation = false;
    loop {
        run.control.wait_intake().await;
        if has_intent(run) {
            break;
        }
        apply_inbox(run, messages, version).await;
        if has_intent(run) {
            break;
        }
        if steps >= limits.max_steps {
            run.control.choose(EndIntent::Limited("max_steps".into()));
            break;
        }
        let watermark = {
            let mut gate = run.control.gate.lock().unwrap();
            if gate.intake > 0 || !gate.inbox.is_empty() {
                continue;
            }
            gate.step_cancel = tokio_util::sync::CancellationToken::new();
            gate.stage = Stage::Preparing;
            gate.watermark
        };
        if steps == 0
            && messages
                .last()
                .is_some_and(|entry| matches!(entry.message, Message::Assistant(_)))
        {
            continuation = true;
        }
        let snapshot = ContextSnapshot {
            agent_id: agent.into(),
            run_id: run.id().into(),
            step: steps,
            version: *version,
            input_watermark: watermark,
            messages: messages.clone(),
            provider_continuation: continuation,
        };
        let prepared = match AssertUnwindSafe(bindings.model.prepare(snapshot.clone()))
            .catch_unwind()
            .await
            .unwrap_or_else(|_| {
                Err(RuntimeError::new(
                    "prepare_failure",
                    "model preparation panicked",
                ))
            }) {
            Ok(p) => p,
            Err(e) => {
                run.control.choose(EndIntent::Failed((&e).into()));
                break;
            }
        };
        commit_confirmed(
            bindings.journal.as_ref(),
            &new_id(),
            vec![Fact::StepPlanned {
                run_id: run.id().into(),
                step: steps,
                version: *version,
                input_watermark: watermark,
                specification: prepared.specification.clone(),
            }],
        )
        .await;
        run.control.gate.lock().unwrap().stage = Stage::CallingModel;
        run.control.publish();
        let mut attempts = 0;
        let model_result = loop {
            let result = work(
                agent,
                run,
                steps,
                "model",
                serde_json::json!({"context_version":snapshot.version}),
                async |context| {
                    context.wait_for_admission().await?;
                    prepared.model.invoke(context).await
                },
            )
            .await;
            match result {
                Err(error)
                    if error.kind == "input_pending"
                        && error.observations.is_empty()
                        && error.unknown_effects.is_empty() =>
                {
                    if wait_step_admission(agent, run, steps, snapshot.input_watermark)
                        .await
                        .is_err()
                    {
                        break Err(RuntimeError::cancelled());
                    }
                }
                Err(ref error)
                    if error.retryable
                        && error.observations.is_empty()
                        && error.unknown_effects.is_empty()
                        && attempts < prepared.retries
                        && !has_pending(run)
                        && !has_intent(run) =>
                {
                    attempts += 1;
                }
                other => break other,
            }
        };
        steps += 1;
        let observation = match model_result {
            Ok(observation) => observation,
            Err(error) => {
                unknown.extend(error.unknown_effects.clone());
                apply_messages(
                    bindings.journal.as_ref(),
                    run.id(),
                    messages,
                    version,
                    error.observations.clone(),
                    false,
                )
                .await;
                if has_intent(run) {
                    break;
                }
                if !error.unknown_effects.is_empty() {
                    run.control.choose(EndIntent::Failed((&error).into()));
                    break;
                }
                if has_pending(run) {
                    continuation = false;
                    continue;
                }
                run.control.gate.lock().unwrap().stage = Stage::Recovering;
                let recovered = work(
                    agent,
                    run,
                    steps,
                    "recovery",
                    serde_json::json!({"failure":error}),
                    async |context| {
                        context.wait_for_admission().await?;
                        bindings.model.recover(&error, context).await
                    },
                )
                .await;
                match recovered {
                    Ok(Some(replacement)) => {
                        apply_messages(
                            bindings.journal.as_ref(),
                            run.id(),
                            messages,
                            version,
                            replacement.into_iter().map(RecordedMessage::from).collect(),
                            true,
                        )
                        .await;
                        continuation = false;
                        continue;
                    }
                    _ => {
                        run.control.choose(EndIntent::Failed((&error).into()));
                        break;
                    }
                }
            }
        };
        let decision = observation.decision().clone();
        let calls = observation
            .call_occurrences()
            .map(|(source, call)| (source, call.clone()))
            .collect::<Vec<_>>();
        let answer = observation.final_answer();
        // WorkSettled already records the immutable proposal. Context adoption
        // follows policy; a rejected answer must not poison the next request.
        let proposed_message = observation.message().clone();
        let answer_message_id = proposed_message.id.clone();
        let policy = bindings.policy.clone();
        let policy_context = snapshot.clone();
        let policy_decision = work(
            agent,
            run,
            steps,
            "policy",
            serde_json::json!({"context_version":snapshot.version,"proposal":decision,"proposal_message":proposed_message.id}),
            async |context| {
                context.wait_for_admission().await?;
                // A host policy must not occupy the async executor or detach a CPU
                // worker. Stop waits for this owned task if it cannot cooperate.
                tokio::task::spawn_blocking(move || {
                    if context.cancellation.is_cancelled() {
                        return Err(RuntimeError::cancelled());
                    }
                    Ok(policy.decide(&observation, &policy_context))
                })
                .await
                .map_err(|error| RuntimeError::new("policy_failure", error.to_string()))?
            },
        )
        .await;
        let rejected = matches!(&policy_decision, Ok(PolicyDecision::Reject(_)));
        if !rejected || !calls.is_empty() {
            apply_messages(
                bindings.journal.as_ref(),
                run.id(),
                messages,
                version,
                vec![proposed_message],
                false,
            )
            .await;
        }
        match policy_decision {
            Ok(PolicyDecision::Proceed) => {}
            Ok(PolicyDecision::Limit(reason)) => {
                run.control.choose(EndIntent::Limited(reason));
            }
            Ok(PolicyDecision::Reject(failure)) => {
                run.control.choose(EndIntent::Failed(failure));
            }
            Err(error) if error.kind == "cancelled" && !has_intent(run) && has_pending(run) => {}
            Err(error) => {
                run.control.choose(EndIntent::Failed((&error).into()));
            }
        }
        if let ModelDecision::Limited(reason) = &decision {
            run.control.choose(EndIntent::Limited(reason.clone()));
        }
        continuation = matches!(decision, ModelDecision::Continue);
        run.control.gate.lock().unwrap().stage = Stage::ExecutingTools;
        run.control.publish();
        let mut results = vec![];
        let mut batch = vec![];
        let parallel = prepared
            .max_parallel_tools
            .max(1)
            .min(limits.max_parallel_tools);
        for (source, call) in calls {
            if prepared.tools.execution_mode(&call) == ExecutionMode::Barrier {
                results.extend(
                    tool_batch(
                        agent,
                        run,
                        steps,
                        prepared.tools.as_ref(),
                        std::mem::take(&mut batch),
                    )
                    .await,
                );
                results.push(
                    tool_call(agent, run, steps, prepared.tools.as_ref(), source, call).await,
                );
            } else {
                batch.push((source, call));
                if batch.len() == parallel {
                    results.extend(
                        tool_batch(
                            agent,
                            run,
                            steps,
                            prepared.tools.as_ref(),
                            std::mem::take(&mut batch),
                        )
                        .await,
                    );
                }
            }
        }
        results.extend(tool_batch(agent, run, steps, prepared.tools.as_ref(), batch).await);
        let mut replacement = None;
        let mut tool_messages = Vec::new();
        for result in results {
            unknown.extend(result.unknown_effects);
            tool_messages.extend(result.messages);
            if result.new_context.is_some() {
                replacement = result.new_context;
            }
        }
        // One atomic adoption prevents a crash from adopting a tool's result
        // but losing its synthetic context, or vice versa.
        apply_messages(
            bindings.journal.as_ref(),
            run.id(),
            messages,
            version,
            order_tool_messages(tool_messages),
            false,
        )
        .await;
        if has_intent(run) {
            break;
        }
        if !unknown.is_empty() {
            run.control.choose(EndIntent::Failed(Failure {
                kind: "external_outcome_unknown".into(),
                message: "external tool outcome remains unconfirmed".into(),
            }));
            break;
        }
        if let Some(replacement) = replacement {
            apply_messages(
                bindings.journal.as_ref(),
                run.id(),
                messages,
                version,
                replacement.into_iter().map(RecordedMessage::from).collect(),
                true,
            )
            .await;
            continuation = false;
            continue;
        }
        if has_pending(run) {
            continuation = false;
            continue;
        }
        match decision {
            ModelDecision::Complete => {
                join_children(run).await;
                if let Some(scope) = run.control.scope.get() {
                    if scope.root_agent_id() == agent && !scope.completion_ready(run).await {
                        continuation = false;
                        continue;
                    }
                }
                if run.control.choose(EndIntent::Completed) {
                    final_answer = answer;
                    answer_message_ids.push(answer_message_id);
                    break;
                }
            }
            ModelDecision::Limited(reason) => {
                run.control.choose(EndIntent::Limited(reason));
                break;
            }
            _ => {}
        }
    }
    join_children(run).await;
    if let Some(scope) = run.control.scope.get() {
        if scope.root_agent_id() == agent {
            scope.drain().await;
        }
    }
    run.control.wait_intake().await;
    let (intent, unadopted) = {
        let mut gate = run.control.gate.lock().unwrap();
        (
            gate.intent
                .clone()
                .unwrap_or_else(|| EndIntent::Failed("controller ended without intent".into())),
            std::mem::take(&mut gate.inbox)
                .into_values()
                .map(|i| i.receipt.input_id)
                .collect::<Vec<_>>(),
        )
    };
    commit_confirmed(
        bindings.journal.as_ref(),
        &format!("intent:{}", run.id()),
        vec![Fact::StopRecorded {
            run_id: run.id().into(),
            intent: intent.clone(),
        }],
    )
    .await;
    if !unadopted.is_empty() {
        commit_confirmed(
            bindings.journal.as_ref(),
            &new_id(),
            vec![Fact::InputsNotApplied {
                run_id: run.id().into(),
                inputs: unadopted,
                reason: format!("{intent:?}"),
            }],
        )
        .await;
    }
    let jobs = std::mem::take(&mut *run.control.intake_jobs.lock().unwrap());
    let mut cleanup_errors = vec![];
    for job in jobs {
        if let Err(error) = job.await {
            cleanup_errors.push(error.to_string());
        }
    }
    let outcome = RunOutcome {
        run_id: run.id().into(),
        intent,
        final_answer,
        answer_message_ids,
        steps,
        cleanup_errors,
        unknown_effects: unknown,
    };
    commit_confirmed(
        bindings.journal.as_ref(),
        &format!("finished:{}", run.id()),
        vec![Fact::RunFinished {
            outcome: outcome.clone(),
        }],
    )
    .await;
    run.control.gate.lock().unwrap().finished = true;
    run.control.state.send_modify(|state| {
        state.state = RunState::Finished {
            outcome: outcome.clone(),
        };
        state.pending_inputs = 0;
        state.active_work = 0;
    });
    run.control.notify_activity();
    if let Some(scope) = run.control.scope.get() {
        scope.finished(agent, run, outcome).await;
    }
}

async fn tool_batch(
    agent: &str,
    run: &RunHandle,
    step: usize,
    tools: &dyn ToolPlan,
    calls: Vec<(CallRef, ToolCall)>,
) -> Vec<ToolObservation> {
    join_all(
        calls
            .into_iter()
            .map(|(source, call)| tool_call(agent, run, step, tools, source, call)),
    )
    .await
}
async fn tool_call(
    agent: &str,
    run: &RunHandle,
    step: usize,
    tools: &dyn ToolPlan,
    source: CallRef,
    call: ToolCall,
) -> ToolObservation {
    let settled = loop {
        let result = work(
            agent,
            run,
            step,
            "tool",
            serde_json::json!({"call":call,"call_ref":source}),
            async |context| {
                let mut observation = super::tool::execute(tools, &call, context).await?;
                for message in &mut observation.messages {
                    if !message.metadata.is_object() {
                        message.metadata = serde_json::json!({});
                    }
                    message.metadata["call_ref"] = serde_json::json!(source);
                }
                if !observation.unknown_effects.is_empty() {
                    run.control.choose(EndIntent::Failed(Failure {
                        kind: "external_outcome_unknown".into(),
                        message: "external tool outcome remains unconfirmed".into(),
                    }));
                }
                Ok(observation)
            },
        )
        .await;
        if result.as_ref().err().is_some_and(|error| {
            error.kind == "input_pending"
                && error.observations.is_empty()
                && error.unknown_effects.is_empty()
        }) {
            if wait_step_admission(agent, run, step, run.snapshot().input_watermark)
                .await
                .is_ok()
            {
                continue;
            }
        }
        break result;
    };
    match settled {
        Ok(observation) => observation,
        Err(error) => {
            let mut result = super::tool::failed(&call, error);
            for message in &mut result.messages {
                message.metadata["call_ref"] = serde_json::json!(source);
            }
            result
        }
    }
}

async fn join_children(run: &RunHandle) {
    let children = run
        .control
        .gate
        .lock()
        .unwrap()
        .children
        .values()
        .cloned()
        .collect::<Vec<_>>();
    for child in children {
        let _ = child.wait().await;
    }
    run.control
        .gate
        .lock()
        .unwrap()
        .children
        .retain(|_, child| !matches!(child.snapshot().state, RunState::Finished { .. }));
}

trait RecordWork {
    fn record_work(&mut self, id: &str);
}
fn stamp(message: &mut RecordedMessage, id: &str) {
    message.stamp_work(id);
}
impl RecordWork for ModelObservation {
    fn record_work(&mut self, id: &str) {
        self.stamp_work(id);
    }
}
impl RecordWork for ToolObservation {
    fn record_work(&mut self, id: &str) {
        for message in &mut self.messages {
            stamp(message, id);
        }
    }
}
impl RecordWork for Option<Vec<RecordedMessage>> {
    fn record_work(&mut self, id: &str) {
        if let Some(messages) = self {
            for message in messages {
                stamp(message, id);
            }
        }
    }
}

impl RecordWork for PolicyDecision {
    fn record_work(&mut self, _: &str) {}
}

async fn wait_step_admission(
    agent: &str,
    run: &RunHandle,
    step: usize,
    watermark: u64,
) -> Result<()> {
    let cancellation = run.control.gate.lock().unwrap().step_cancel.clone();
    WorkContext {
        agent_id: agent.into(),
        run_id: run.id().into(),
        work_id: String::new(),
        step,
        input_watermark: watermark,
        cancellation,
        control: run.control.clone(),
    }
    .wait_for_admission()
    .await
}
