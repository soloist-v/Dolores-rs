//! Reliable facts and idempotent commits; event subscribers are never writers.
use super::*;
use async_trait::async_trait;
use rig_core::message::Message;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "fact", rename_all = "snake_case")]
pub enum Fact {
    Control {
        scope_id: String,
        event: super::cooperation::ControlEvent,
    },
    RunQueued {
        run_id: RunId,
    },
    ChildBound {
        run_id: RunId,
        child_agent: String,
        child_run: RunId,
        step: usize,
    },
    InputAccepted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<super::InputSource>,
        receipt: InputReceipt,
        message: Message,
    },
    InputsApplied {
        run_id: RunId,
        inputs: Vec<InputId>,
        version: u64,
    },
    InputsNotApplied {
        run_id: RunId,
        inputs: Vec<InputId>,
        reason: String,
    },
    StepPlanned {
        run_id: RunId,
        step: usize,
        version: u64,
        input_watermark: u64,
        specification: serde_json::Value,
    },
    WorkPlanned {
        run_id: RunId,
        work_id: String,
        step: usize,
        kind: String,
        #[serde(default)]
        input: serde_json::Value,
    },
    WorkSettled {
        run_id: RunId,
        work_id: String,
        error: Option<String>,
        observation: serde_json::Value,
    },
    MessagesApplied {
        run_id: RunId,
        version: u64,
        messages: Vec<RecordedMessage>,
        reset: bool,
    },
    StopRecorded {
        run_id: RunId,
        intent: EndIntent,
    },
    RunFinished {
        outcome: RunOutcome,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitReceipt {
    pub sequence: u64,
    pub facts: Vec<Fact>,
}

#[derive(Debug, Clone, Default)]
pub struct RestoredAgent {
    pub messages: Vec<RecordedMessage>,
    pub version: u64,
    pub sequence: u64,
}

#[async_trait]
pub trait AgentJournal: Send + Sync {
    /// Acquire exclusive controller ownership and resolve interrupted local work.
    async fn open(&self, agent_id: &str) -> Result<RestoredAgent>;
    /// Same key and payload must resolve to the same receipt. Unknown commit outcomes
    /// must be resolved using this key, never by re-executing an external operation.
    async fn commit(&self, key: &str, facts: Vec<Fact>) -> Result<CommitReceipt>;
    async fn resolve(&self, key: &str) -> Result<Option<CommitReceipt>>;
    async fn close(&self) -> Result<()>;
    async fn read_messages(&self, ids: &[String]) -> Result<Vec<RecordedMessage>>;
    async fn run_exists(&self, id: &str) -> Result<bool>;
}

#[derive(Default)]
pub struct MemoryJournal {
    state: Mutex<MemoryState>,
}
#[derive(Default)]
struct MemoryState {
    open: bool,
    seq: u64,
    commits: HashMap<String, CommitReceipt>,
    restored: RestoredAgent,
}
impl MemoryJournal {
    pub fn facts(&self) -> Vec<Fact> {
        let state = self.state.lock().unwrap();
        let mut commits = state.commits.values().collect::<Vec<_>>();
        commits.sort_by_key(|c| c.sequence);
        commits.into_iter().flat_map(|c| c.facts.clone()).collect()
    }
}

pub fn apply_restored(state: &mut RestoredAgent, facts: &[Fact], sequence: u64) {
    for fact in facts {
        match fact {
            Fact::InputAccepted { .. } => {}
            Fact::MessagesApplied {
                messages,
                version,
                reset,
                ..
            } => {
                if *reset {
                    state.messages.clear();
                }
                state.messages.extend(messages.iter().cloned());
                state.version = *version;
            }
            _ => {}
        }
    }
    state.sequence = sequence;
}

#[async_trait]
impl AgentJournal for MemoryJournal {
    async fn run_exists(&self, id: &str) -> Result<bool> {
        Ok(self
            .facts()
            .iter()
            .any(|f| matches!(f,Fact::RunQueued{run_id} if run_id==id)))
    }
    async fn read_messages(&self, ids: &[String]) -> Result<Vec<RecordedMessage>> {
        let state = self.state.lock().unwrap();
        ids.iter()
            .map(|id| {
                state
                    .commits
                    .values()
                    .flat_map(|r| &r.facts)
                    .find_map(|f| match f {
                        Fact::MessagesApplied { messages, .. } => {
                            messages.iter().find(|m| &m.id == id).cloned()
                        }
                        _ => None,
                    })
                    .ok_or_else(|| RuntimeError::new("message_not_found", id.clone()))
            })
            .collect()
    }
    async fn open(&self, _agent_id: &str) -> Result<RestoredAgent> {
        let mut state = self.state.lock().unwrap();
        if state.open {
            return Err(RuntimeError::new(
                "ownership",
                "journal already has a controller",
            ));
        }
        state.open = true;
        Ok(state.restored.clone())
    }
    async fn commit(&self, key: &str, mut facts: Vec<Fact>) -> Result<CommitReceipt> {
        let mut state = self.state.lock().unwrap();
        if let Some(receipt) = state.commits.get(key) {
            return Ok(receipt.clone());
        }
        if !state.open {
            return Err(RuntimeError::new(
                "ownership",
                "journal write lease is closed",
            ));
        }
        state.seq += 1;
        let seq = state.seq;
        for fact in &mut facts {
            if let Fact::InputAccepted { receipt, .. } = fact {
                receipt.sequence = seq;
            }
        }
        apply_restored(&mut state.restored, &facts, seq);
        let receipt = CommitReceipt {
            sequence: seq,
            facts,
        };
        state.commits.insert(key.into(), receipt.clone());
        Ok(receipt)
    }
    async fn resolve(&self, key: &str) -> Result<Option<CommitReceipt>> {
        Ok(self.state.lock().unwrap().commits.get(key).cloned())
    }
    async fn close(&self) -> Result<()> {
        self.state.lock().unwrap().open = false;
        Ok(())
    }
}
