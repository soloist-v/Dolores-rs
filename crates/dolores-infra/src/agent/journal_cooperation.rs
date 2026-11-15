//! Resolve coordination intents after losing a process. Only immutable target
//! receipts are inspected; no model request or tool action is replayed.
use crate::storage::SessionStore;
use dolores_core::agent::{cooperation::ControlEvent, journal::*, *};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(super) async fn recover(
    commits: &[CommitReceipt],
    session: &SessionStore,
    global: Option<&sqlx::SqlitePool>,
) -> Result<Vec<Fact>> {
    let mut scopes = BTreeMap::<String, (bool, HashSet<String>)>::new();
    let mut prepared = HashMap::new();
    let mut settled = HashSet::new();
    let mut reserved = HashMap::new();
    let mut bound = HashSet::new();
    let mut abandoned = HashSet::new();
    let mut notices = HashSet::new();
    let mut parents = HashMap::new();
    let mut runs = HashMap::new();
    for commit in commits {
        for fact in &commit.facts {
            if let Fact::Control { scope_id, event } = fact {
                match event {
                    ControlEvent::RunReserved { agent_id, run_id } => {
                        reserved.insert(run_id.clone(), (scope_id.clone(), agent_id.clone()));
                        runs.insert(run_id.clone(), (scope_id.clone(), agent_id.clone()));
                    }
                    ControlEvent::RunBound { run_id, .. } => {
                        bound.insert(run_id.clone());
                    }
                    ControlEvent::RunAbandoned { run_id, .. } => {
                        bound.insert(run_id.clone());
                        abandoned.insert(run_id.clone());
                    }
                    ControlEvent::ScopeOpened { .. } => {
                        scopes.entry(scope_id.clone()).or_default();
                    }
                    ControlEvent::ScopeClosed => {
                        scopes.entry(scope_id.clone()).or_default().0 = true;
                    }
                    ControlEvent::RunNoticeSettled { run_id, .. } => {
                        notices.insert(run_id.clone());
                    }
                    ControlEvent::AgentReserved {
                        agent_id,
                        parent_id,
                        ..
                    } => {
                        parents.insert(agent_id.clone(), parent_id.clone());
                        scopes
                            .entry(scope_id.clone())
                            .or_default()
                            .1
                            .insert(agent_id.clone());
                    }
                    ControlEvent::AgentClosed { agent_id } => {
                        scopes
                            .entry(scope_id.clone())
                            .or_default()
                            .1
                            .remove(agent_id);
                    }
                    ControlEvent::DeliveryPrepared {
                        message_id,
                        target_agent,
                        requested_run,
                        input,
                    } => {
                        prepared.insert(
                            message_id.clone(),
                            (
                                scope_id.clone(),
                                target_agent.clone(),
                                requested_run.clone(),
                                input.clone(),
                            ),
                        );
                    }
                    ControlEvent::DeliverySettled { message_id, .. } => {
                        settled.insert(message_id.clone());
                    }
                    _ => {}
                }
            }
        }
    }
    let mut facts = vec![];
    for (run_id, (scope_id, agent_id)) in reserved {
        if !bound.contains(&run_id) {
            let target = target_pool(session, global, &agent_id).await?;
            let admitted = if let Some(pool) = target {
                sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM inputs WHERE run_id=?)")
                    .bind(&run_id)
                    .fetch_one(&pool)
                    .await
                    .map_err(error)?
            } else {
                false
            };
            if !admitted {
                abandoned.insert(run_id.clone());
            }
            let event = if admitted {
                ControlEvent::RunBound { agent_id, run_id }
            } else {
                ControlEvent::RunAbandoned {
                    agent_id,
                    run_id,
                    reason: "process_lost_before_input_acceptance".into(),
                }
            };
            facts.push(Fact::Control { scope_id, event });
        }
    }

    for (run_id, (scope_id, agent_id)) in runs {
        if !notices.contains(&run_id) && !abandoned.contains(&run_id) {
            if let Some(parent) = parents.get(&agent_id) {
                let message_id =
                    dolores_core::agent::cooperation::control_id(&scope_id, "notice", &run_id);
                let receipt = lookup_target(session, global, parent, &message_id).await?;
                let error = receipt
                    .is_none()
                    .then(|| "scope_process_lost_before_notice_acceptance".into());
                facts.push(Fact::Control {
                    scope_id,
                    event: ControlEvent::RunNoticeSettled {
                        agent_id,
                        run_id,
                        message_id,
                        receipt,
                        error,
                    },
                });
            }
        }
    }
    for (message_id, (scope_id, target, requested, input)) in prepared {
        if !settled.contains(&message_id) {
            let receipt = lookup_target(session, global, &target, &input.command_key).await?;
            if let Some(receipt) = &receipt {
                if receipt.fingerprint != input.fingerprint()
                    || requested.as_deref().is_some_and(|id| id != receipt.run_id)
                {
                    return Err(RuntimeError::new(
                        "delivery_conflict",
                        "prepared delivery disagrees with target receipt",
                    ));
                }
            }
            let error = receipt
                .is_none()
                .then(|| "process_lost_before_target_acceptance".into());
            facts.push(Fact::Control {
                scope_id,
                event: ControlEvent::DeliverySettled {
                    message_id,
                    receipt,
                    error,
                },
            });
        }
    }
    for (scope_id, (closed, nodes)) in scopes {
        if !closed {
            facts.push(Fact::Control {
                scope_id: scope_id.clone(),
                event: ControlEvent::ScopeSealing {
                    reason: "process_lost".into(),
                },
            });
            for agent_id in nodes {
                facts.push(Fact::Control {
                    scope_id: scope_id.clone(),
                    event: ControlEvent::AgentClosed { agent_id },
                });
            }
            facts.push(Fact::Control {
                scope_id,
                event: ControlEvent::ScopeClosed,
            });
        }
    }
    Ok(facts)
}
async fn lookup_target(
    session: &SessionStore,
    global: Option<&sqlx::SqlitePool>,
    target: &str,
    key: &str,
) -> Result<Option<InputReceipt>> {
    let Some(pool) = target_pool(session, global, target).await? else {
        return Ok(None);
    };
    let facts: Option<String> =
        sqlx::query_scalar("SELECT facts_json FROM commits WHERE command_key=?")
            .bind(format!("input:{key}"))
            .fetch_optional(&pool)
            .await
            .map_err(error)?;
    let Some(facts) = facts else { return Ok(None) };
    let values: serde_json::Value = serde_json::from_str(&facts).map_err(error)?;
    values
        .as_array()
        .and_then(|facts| facts.iter().find(|v| v["fact"] == "input_accepted"))
        .map(|v| serde_json::from_value(v["receipt"].clone()).map_err(error))
        .transpose()
}
async fn target_pool(
    session: &SessionStore,
    global: Option<&sqlx::SqlitePool>,
    target: &str,
) -> Result<Option<sqlx::SqlitePool>> {
    let pool = if target == session.session_id() {
        session.read_pool().clone()
    } else {
        let global = global.ok_or_else(|| {
            RuntimeError::new(
                "delivery_unresolved",
                "target directory is unavailable; delivery remains unresolved",
            )
        })?;
        let path: Option<String> =
            sqlx::query_scalar("SELECT conversation_path FROM sessions WHERE id=?")
                .bind(target)
                .fetch_optional(global)
                .await
                .map_err(error)?;
        let Some(path) = path else { return Ok(None) };
        // Read-only and no journal open: inspecting acceptance grants no runtime ownership.
        sqlx::SqlitePool::connect_with(
            sqlx::sqlite::SqliteConnectOptions::new()
                .filename(path)
                .read_only(true),
        )
        .await
        .map_err(error)?
    };
    Ok(Some(pool))
}
fn error(e: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::new("delivery_recovery", e.to_string())
}
