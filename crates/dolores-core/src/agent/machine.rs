//! Decisions derived from committed facts. No I/O and no mutable run-state mirror.
use crate::{commit::*, identity::*};
use rig_core::message::Message;

pub struct RunMachine;

impl RunMachine {
    /// A queued input becomes a conversation message only at this boundary.
    pub fn start_next(
        snapshot: &SessionSnapshot,
        boot: HostBootId,
        instructions: &str,
    ) -> CommitResult<Option<(RunId, Vec<SessionChange>)>> {
        if snapshot.deleted {
            return Err(CommitError::Conflict("session is deleted".into()));
        }
        if snapshot
            .runs
            .iter()
            .any(|run| run.status == RunStatus::Active)
        {
            return Ok(None);
        }
        let Some(run) = snapshot
            .runs
            .iter()
            .find(|run| run.status == RunStatus::Queued)
        else {
            return Ok(None);
        };
        let mut conversation = snapshot.conversation.clone();
        if conversation.messages().is_empty() && !instructions.trim().is_empty() {
            conversation.push(Message::system(instructions));
        }
        conversation.push(Message::User {
            content: run.input.clone(),
        });
        Ok(Some((
            run.id,
            vec![
                SessionChange::Activate { id: run.id, boot },
                SessionChange::Edit(ConversationEdit {
                    expected: snapshot.context,
                    run: run.id,
                    changes: conversation.take_unsaved(),
                    observations: vec![],
                }),
            ],
        )))
    }

    pub fn finish(
        snapshot: &SessionSnapshot,
        run: RunId,
        status: RunStatus,
    ) -> CommitResult<SessionChange> {
        if !status.is_terminal() {
            return Err(CommitError::Invalid("run result must be terminal".into()));
        }
        let current = snapshot
            .runs
            .iter()
            .find(|record| record.id == run)
            .ok_or_else(|| CommitError::Conflict("run is no longer owned by this actor".into()))?;
        if current.status != RunStatus::Active && status != RunStatus::Stopped {
            return Err(CommitError::Conflict(
                "only an active run can produce a result".into(),
            ));
        }
        Ok(SessionChange::Finish { id: run, status })
    }
}
