use super::CoreService;
use dolores_core::agent::cooperation::{
    AgentLifecycle, AgentPage, AgentSummary, ControlEvent, TaskSummary,
};
use dolores_infra::database::model::{SessionData, Table};
use sqlx::Row;
use std::collections::BTreeMap;
mod overview;
mod conversation;

impl CoreService {
    pub async fn agent_delivery(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let store = self.ctx.data_home().open_session(session_id).await?;
        let rows:Vec<(String,String)>=sqlx::query_as("SELECT scope_id,payload_hash FROM agent_control_records WHERE message_id=? AND event_kind IN ('delivery_prepared','delivery_settled') ORDER BY commit_seq").bind(message_id).fetch_all(store.read_pool()).await?;
        let mut result = None;
        for (scope, hash) in rows {
            let event: ControlEvent =
                dolores_infra::storage::conversation::resources::json(store.read_pool(), &hash)
                    .await?;
            match event {
                ControlEvent::DeliveryPrepared { target_agent, .. } => {
                    result = Some(
                        serde_json::json!({"scopeId":scope,"messageId":message_id,"targetAgentId":target_agent,"status":"prepared"}),
                    )
                }
                ControlEvent::DeliverySettled { receipt, error, .. } => {
                    let value = result.get_or_insert_with(
                        || serde_json::json!({"scopeId":scope,"messageId":message_id}),
                    );
                    value["status"] = serde_json::json!("settled");
                    value["receipt"] = serde_json::to_value(receipt)?;
                    value["error"] = serde_json::to_value(error)?;
                }
                _ => {}
            }
        }
        Ok(result)
    }
    /// Live and historical directory share one API. Reading an old task never
    /// opens an actor, changes a model, or grants cooperation authority.
    pub async fn agent_directory(
        &self,
        session_id: &str,
        requested_scope: Option<&str>,
    ) -> anyhow::Result<Option<AgentPage>> {
        if let Some(handle) = self.ctx.agent_manager().get(session_id) {
            if let Some(scope) = handle.runtime().task_scope() {
                if requested_scope.is_none_or(|id| id == scope.id()) {
                    return Ok(Some(scope.directory(session_id)));
                }
            }
        }
        let mut root = SessionData::find_by_id(self.ctx.data_home().db_pool(), session_id).await?;
        let mut seen = std::collections::HashSet::new();
        while let Some(parent) = root.parent_id.clone() {
            anyhow::ensure!(seen.insert(root.id.clone()), "invalid agent ancestry");
            root = SessionData::find_by_id(self.ctx.data_home().db_pool(), &parent).await?;
        }
        let store = self.ctx.data_home().open_session(&root.id).await?;
        let pool = store.read_pool();
        let scope = if let Some(id) = requested_scope {
            Some(id.to_owned())
        } else {
            sqlx::query_scalar("SELECT scope_id FROM agent_control_records WHERE event_kind='scope_opened' ORDER BY commit_seq DESC LIMIT 1").fetch_optional(pool).await?
        };
        let Some(scope_id) = scope else {
            return Ok(None);
        };
        let rows=sqlx::query("SELECT payload_hash,commit_seq FROM agent_control_records WHERE scope_id=? ORDER BY commit_seq").bind(&scope_id).fetch_all(pool).await?;
        if rows.is_empty() {
            return Ok(None);
        }
        let mut nodes = BTreeMap::new();
        let mut revision = 0;
        let mut closed = false;
        nodes.insert(
            root.id.clone(),
            AgentSummary {
                id: root.id.clone(),
                parent_id: None,
                title: root.name.clone(),
                task: None,
                lifecycle: AgentLifecycle::Open,
                activity: "idle".into(),
                current_run_id: Some(scope_id.clone()),
                can_send: false,
                can_wait: false,
                can_close: false,
            },
        );
        for row in rows {
            revision = revision.max(row.get::<i64, _>("commit_seq") as u64);
            let event: ControlEvent = serde_json::from_value(
                dolores_infra::storage::conversation::resources::json(
                    pool,
                    &row.get::<String, _>("payload_hash"),
                )
                .await?,
            )?;
            match event {
                ControlEvent::AgentReserved {
                    agent_id,
                    parent_id,
                    title,
                    task: _,
                } => {
                    nodes.insert(
                        agent_id.clone(),
                        AgentSummary {
                            id: agent_id,
                            parent_id: Some(parent_id),
                            title,
                            task: None,
                            lifecycle: AgentLifecycle::Opening,
                            activity: "opening".into(),
                            current_run_id: None,
                            can_send: false,
                            can_wait: false,
                            can_close: false,
                        },
                    );
                }
                ControlEvent::AgentOpened { agent_id } => {
                    if let Some(n) = nodes.get_mut(&agent_id) {
                        n.lifecycle = AgentLifecycle::Open;
                        n.activity = "idle".into();
                    }
                }
                ControlEvent::AgentClosing { agent_id } => {
                    if let Some(n) = nodes.get_mut(&agent_id) {
                        n.lifecycle = AgentLifecycle::Closing;
                        n.activity = "closing".into();
                    }
                }
                ControlEvent::AgentClosed { agent_id } => {
                    if let Some(n) = nodes.get_mut(&agent_id) {
                        n.lifecycle = AgentLifecycle::Closed;
                        n.activity = "closed".into();
                    }
                }
                ControlEvent::RunBound { agent_id, run_id } => {
                    if let Some(n) = nodes.get_mut(&agent_id) {
                        n.current_run_id = Some(run_id);
                    }
                }
                ControlEvent::ScopeClosed => closed = true,
                _ => {}
            }
        }
        if closed {
            for n in nodes.values_mut().filter(|n| n.parent_id.is_some()) {
                n.lifecycle = AgentLifecycle::Closed;
                n.activity = "closed".into();
            }
        }
        // Formal tasks are loaded from accepted User/Delegation inputs, never
        // inferred from a peer message or runtime notice.
        for n in nodes.values_mut() {
            let Ok(session) = self.ctx.data_home().open_session(&n.id).await else {
                continue;
            };
            let task:Option<(String,String,String)>=sqlx::query_as("SELECT i.input_id,COALESCE(s.origin_json,'{\"kind\":\"user\"}'),i.message_id FROM inputs i JOIN messages m ON m.message_id=i.message_id LEFT JOIN input_sources s ON s.input_id=i.input_id WHERE json_extract(COALESCE(s.origin_json,'{\"kind\":\"user\"}'),'$.kind') IN ('user','delegation') AND (? IS NULL OR i.run_id=?) ORDER BY i.accepted_commit_seq DESC LIMIT 1").bind(if n.parent_id.is_none(){Some(scope_id.as_str())}else{None}).bind(if n.parent_id.is_none(){Some(scope_id.as_str())}else{None}).fetch_optional(session.read_pool()).await?;
            if let Some((id, origin, message_id)) = task {
                let record = dolores_infra::storage::conversation::records::load_record_on(
                    &mut *session.read_pool().acquire().await?,
                    &message_id,
                )
                .await?;
                let text = match record.message {
                    rig_core::message::Message::User { content } => content
                        .into_iter()
                        .filter_map(|part| {
                            if let rig_core::message::UserContent::Text(t) = part {
                                Some(t.text)
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                };
                n.task = Some(TaskSummary {
                    origin: serde_json::from_str::<serde_json::Value>(&origin)?["kind"]
                        .as_str()
                        .unwrap_or("user")
                        .into(),
                    message_id: id,
                    summary: text.chars().take(240).collect(),
                    truncated: text.chars().count() > 240,
                });
            }
        }
        Ok(Some(AgentPage {
            scope_id,
            self_id: session_id.into(),
            revision,
            agents: nodes.into_values().collect(),
            next_cursor: None,
        }))
    }
}
