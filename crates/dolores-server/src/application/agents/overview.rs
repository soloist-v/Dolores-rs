//! A read model: the runtime owns live activity, session journals own history.
//! Listing/opening an Agent here never starts an actor or acquires its tools.
use super::CoreService;
use crate::api::{
    AgentCounts, AgentOverview, AgentOverviewEntry, AgentOverviewGroup, AgentOverviewRequest,
};
use anyhow::Result;
use dolores_core::agent::{
    RunState,
    cooperation::{AgentLifecycle, AgentSummary, TaskSummary, activity},
};
use dolores_infra::{
    agent::manager::AgentHandle,
    storage::conversation::run::{self, ConversationRun},
};
use sqlx::FromRow;
use std::collections::{HashMap, HashSet};

#[derive(FromRow)]
struct Route {
    id: String,
    name: String,
    parent_id: Option<String>,
    updated_at: String,
}

fn root_id<'a>(route: &'a Route, routes: &'a HashMap<String, Route>) -> &'a str {
    let mut current = route;
    let mut seen = HashSet::new();
    while let Some(parent) = current.parent_id.as_ref().and_then(|id| routes.get(id)) {
        if !seen.insert(current.id.as_str()) {
            break;
        }
        current = parent;
    }
    &current.id
}

fn live_summary(route: &Route, handle: Option<&AgentHandle>) -> AgentSummary {
    let lifecycle = match handle {
        Some(h) if h.runtime().is_closing() => AgentLifecycle::Closing,
        Some(_) => AgentLifecycle::Open,
        None => AgentLifecycle::Closed,
    };
    let current = handle.and_then(AgentHandle::current_run);
    AgentSummary {
        id: route.id.clone(),
        parent_id: route.parent_id.clone(),
        title: route.name.clone(),
        task: None,
        lifecycle,
        activity: activity(current.as_ref().map(|r| r.snapshot().state), lifecycle),
        current_run_id: current.as_ref().map(|r| r.id().into()),
        // This is observation, never a grant of cooperation/control authority.
        can_send: false,
        can_wait: false,
        can_close: false,
    }
}

fn busy(handle: &AgentHandle) -> bool {
    handle.runtime().is_closing()
        || handle
            .current_run()
            .is_some_and(|r| !matches!(r.snapshot().state, RunState::Finished { .. }))
}

impl CoreService {
    pub async fn agent_overview(&self, request: AgentOverviewRequest) -> Result<AgentOverview> {
        let home = self.ctx.data_home();
        // Only the small routing index is read for off-page sessions. Incomplete
        // creations are kept out, just as in the normal session list.
        let routes: HashMap<String, Route> = sqlx::query_as::<_, Route>(
            "SELECT id,name,parent_id,updated_at FROM sessions WHERE NOT EXISTS \
             (SELECT 1 FROM session_creation_intents i WHERE i.session_id=sessions.id AND i.phase<>'ready')"
        ).fetch_all(home.db_pool()).await?.into_iter().map(|r|(r.id.clone(),r)).collect();
        let live: HashMap<_, _> = self
            .ctx
            .agent_manager()
            .live_agents()
            .into_iter()
            .map(|h| (h.id().to_owned(), h))
            .collect();
        let mut counts = AgentCounts {
            total: routes.len(),
            ..Default::default()
        };
        let mut active_roots = HashSet::new();
        for route in routes.values() {
            match live.get(&route.id) {
                Some(handle) if busy(handle) => {
                    active_roots.insert(root_id(route, &routes).to_owned());
                    let state = live_summary(route, Some(handle)).activity;
                    if matches!(
                        state.as_str(),
                        "awaiting_input" | "awaiting_messages" | "joining_children"
                    ) {
                        counts.waiting += 1;
                    } else {
                        counts.running += 1;
                    }
                }
                Some(_) => counts.idle += 1,
                None => counts.closed += 1,
            }
        }
        let mut groups: HashMap<String, Vec<&Route>> = HashMap::new();
        for route in routes.values() {
            groups
                .entry(root_id(route, &routes).to_owned())
                .or_default()
                .push(route);
        }
        let needle = request.query.trim().to_lowercase();
        let mut roots = groups
            .keys()
            .filter(|root| {
                (!request.active_only || active_roots.contains(*root))
                    && (needle.is_empty()
                        || groups[*root].iter().any(|r| {
                            r.name.to_lowercase().contains(&needle)
                                || r.id.to_lowercase().contains(&needle)
                        }))
            })
            .cloned()
            .collect::<Vec<_>>();
        roots.sort_by(|a, b| {
            active_roots
                .contains(b)
                .cmp(&active_roots.contains(a))
                .then_with(|| routes[b].updated_at.cmp(&routes[a].updated_at))
                .then_with(|| a.cmp(b))
        });
        let total_groups = roots.len();
        let limit = request.limit.unwrap_or(20).clamp(1, 50);
        let mut result = Vec::new();
        for root in roots.into_iter().skip(request.offset).take(limit) {
            let mut nodes = groups.remove(&root).unwrap();
            nodes.sort_by(|a, b| {
                a.updated_at
                    .cmp(&b.updated_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
            let mut agents = Vec::new();
            for route in nodes {
                agents.push(self.overview_entry(route, live.get(&route.id)).await);
            }
            result.push(AgentOverviewGroup {
                session_id: root.clone(),
                title: routes[&root].name.clone(),
                agents,
            });
        }
        let selected = if let Some(route) = request
            .selected_agent_id
            .as_ref()
            .and_then(|id| routes.get(id))
        {
            Some(self.overview_entry(route, live.get(&route.id)).await)
        } else {
            None
        };
        Ok(AgentOverview {
            groups: result,
            counts,
            total_groups,
            offset: request.offset,
            has_more: request.offset.saturating_add(limit) < total_groups,
            selected,
        })
    }

    async fn overview_entry(
        &self,
        route: &Route,
        live: Option<&AgentHandle>,
    ) -> AgentOverviewEntry {
        let mut entry = AgentOverviewEntry {
            agent: live_summary(route, live),
            last_run: None,
            available: true,
            error: None,
            updated_at: route.updated_at.clone(),
        };
        let detail = async {
            let store = self.ctx.data_home().open_session(&route.id).await?;
            let mut tx = store.read_pool().begin().await?;
            // Search text is already indexed by the conversation writer. Never
            // decode images, source envelopes or entire large text files here.
            let task: Option<(String, String, String)> = sqlx::query_as(
                "SELECT i.input_id,COALESCE(json_extract(s.origin_json,'$.kind'),'user'), \
                 substr(COALESCE(ms.text_content,''),1,241) FROM inputs i \
                 LEFT JOIN input_sources s USING(input_id) LEFT JOIN message_search ms USING(message_id) \
                 WHERE COALESCE(json_extract(s.origin_json,'$.kind'),'user') IN ('user','delegation') \
                 ORDER BY i.accepted_commit_seq DESC LIMIT 1"
            )
            .fetch_optional(&mut *tx)
            .await?;
            let last = if let Some(run) = live.and_then(AgentHandle::current_run) {
                let resolution = match run.snapshot().state {
                    RunState::Finished { outcome } => Some(outcome.resolution()),
                    _ => None,
                };
                Some(ConversationRun {
                    run_id: run.id().into(),
                    resolution,
                })
            } else {
                run::latest_on(&mut tx).await?
            };
            tx.commit().await?;
            Ok::<_, anyhow::Error>((task, last))
        }
        .await;
        match detail {
            Ok((task, last)) => {
                entry.agent.task = task.map(|(id, origin, text)| TaskSummary {
                    origin,
                    message_id: id,
                    summary: text.chars().take(240).collect(),
                    truncated: text.chars().count() > 240,
                });
                entry.last_run = last;
            }
            Err(error) => {
                entry.available = false;
                entry.error = Some(error.to_string());
            }
        }
        entry
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dolores_core::agent::{
        InputOrigin, InputReceipt,
        journal::{AgentJournal, Fact},
    };
    use dolores_infra::{agent::journal::SqliteAgentJournal, storage::SessionStore};
    use rig_core::message::Message;

    async fn session(service: &CoreService, id: &str, parent: Option<&str>) {
        let home = service.ctx.data_home();
        let store = SessionStore::open(id.into(), home.sessions_dir().join(id), None)
            .await
            .unwrap();
        sqlx::query("INSERT INTO sessions(id,name,agent_kind,parent_id,session_dir,status,created_at,updated_at) VALUES(?,?,?,?,?,'ready','2026-11-02','2026-11-02')")
            .bind(id).bind(format!("Title {id}")).bind(if parent.is_none(){"main"}else{"sub"}).bind(parent).bind(store.root().to_string_lossy().as_ref()).execute(home.db_pool()).await.unwrap();
        let journal = SqliteAgentJournal::new(store.clone(), None);
        journal.open(id).await.unwrap();
        journal
            .commit(
                "seed",
                vec![
                    Fact::RunQueued {
                        run_id: "run".into(),
                    },
                    Fact::InputAccepted {
                        source: None,
                        receipt: InputReceipt {
                            input_id: format!("task-{id}"),
                            run_id: "run".into(),
                            command_key: format!("task-{id}"),
                            fingerprint: "fixture".into(),
                            sequence: 0,
                            origin: InputOrigin::User,
                            effect: Default::default(),
                        },
                        message: Message::user(format!("Task for {id}")),
                    },
                ],
            )
            .await
            .unwrap();
        // Peer messages cannot replace the formal task in the overview.
        journal
            .commit(
                "peer",
                vec![Fact::InputAccepted {
                    source: None,
                    receipt: InputReceipt {
                        input_id: format!("peer-{id}"),
                        run_id: "run".into(),
                        command_key: format!("peer-{id}"),
                        fingerprint: "peer".into(),
                        sequence: 0,
                        origin: InputOrigin::Agent {
                            sender_agent: "peer".into(),
                            sender_run: "r".into(),
                            sender_work: "w".into(),
                            scope_id: "scope".into(),
                            in_reply_to: None,
                        },
                        effect: dolores_core::agent::InputEffect::Cooperate,
                    },
                    message: Message::user("Peer evidence"),
                }],
            )
            .await
            .unwrap();
        journal.close().await.unwrap();
        store.close_pools().await;
    }

    #[tokio::test]
    async fn overview_lists_all_descendants_pages_roots_and_never_opens_an_actor() {
        let dir = tempfile::tempdir().unwrap();
        let service = CoreService::new(dir.path()).await.unwrap();
        session(&service, "root-a", None).await;
        session(&service, "child", Some("root-a")).await;
        session(&service, "grandchild", Some("child")).await;
        session(&service, "root-b", None).await;
        let page = service
            .agent_overview(AgentOverviewRequest {
                limit: Some(1),
                selected_agent_id: Some("grandchild".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(page.total_groups, 2);
        assert_eq!(page.counts.total, 4);
        assert_eq!(page.counts.closed, 4);
        assert!(page.has_more);
        assert_eq!(page.groups[0].session_id, "root-a");
        assert_eq!(page.groups[0].agents.len(), 3);
        let selected = page.selected.unwrap();
        assert_eq!(selected.agent.parent_id.as_deref(), Some("child"));
        assert_eq!(selected.agent.task.unwrap().summary, "Task for grandchild");
        assert!(selected.last_run.is_some());
        assert!(selected.available);
        assert!(selected.error.is_none());
        let next = service
            .agent_overview(AgentOverviewRequest {
                offset: 1,
                limit: Some(1),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(next.groups[0].session_id, "root-b");
        assert!(!next.has_more);
        let search = service
            .agent_overview(AgentOverviewRequest {
                query: "grandchild".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(search.total_groups, 1);
        assert_eq!(search.groups[0].agents.len(), 3);
        let active = service
            .agent_overview(AgentOverviewRequest {
                active_only: true,
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(active.groups.is_empty());
        assert_eq!(active.counts.total, 4);
        assert!(service.ctx.agent_manager().live_agents().is_empty());
    }
}
