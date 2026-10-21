//! A session's exclusive decision and commit owner. Network work is not its mailbox.
use crate::{agent::machine::RunMachine, commit::*, identity::*};
use rig_core::message::UserContent;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinHandle,
    time::Instant,
};

const COMMAND_CAPACITY: usize = 64;
const CONTROL_CAPACITY: usize = 8;

#[derive(Clone)]
pub struct SessionHandle {
    id: SessionId,
    commands: mpsc::Sender<CommandMessage>,
    controls: mpsc::Sender<Control>,
}

enum CommandMessage {
    Enqueue {
        id: RunId,
        command: Command,
        input: Vec<UserContent>,
        reply: oneshot::Sender<CommitResult<CommitReceipt>>,
    },
    StartNext {
        reply: oneshot::Sender<CommitResult<Option<(RunId, CommitReceipt)>>>,
    },
    Finish {
        run: RunId,
        status: RunStatus,
        reply: oneshot::Sender<CommitResult<CommitReceipt>>,
    },
    Snapshot(oneshot::Sender<CommitResult<Snapshot<SessionSnapshot>>>),
}
enum Control {
    Cancel {
        run: RunId,
        reply: oneshot::Sender<CommitResult<CommitReceipt>>,
    },
    Close(oneshot::Sender<CommitResult<()>>),
}

struct ActorEntry {
    handle: SessionHandle,
    task: Mutex<Option<JoinHandle<CommitResult<()>>>>,
}

#[derive(Default)]
pub struct SessionDirectory {
    actors: Mutex<HashMap<SessionId, Arc<ActorEntry>>>,
    closing: AtomicBool,
}

impl SessionDirectory {
    pub async fn spawn(
        &self,
        writer: Box<dyn SessionCommitter>,
        boot: HostBootId,
        instructions: String,
    ) -> CommitResult<SessionHandle> {
        let id = writer.session_id();
        // Validate recovery before publishing an address for this actor.
        let snapshot = writer.snapshot().await?.data;
        if snapshot.deleted {
            return Err(CommitError::Conflict("session is deleted".into()));
        }
        if snapshot
            .runs
            .iter()
            .any(|run| run.status == RunStatus::Active && run.boot != Some(boot))
        {
            return Err(CommitError::Conflict(
                "recover work from the previous host before starting the actor".into(),
            ));
        }
        let mut actors = self.actors.lock().await;
        if self.closing.load(Ordering::Acquire) {
            return Err(CommitError::Unavailable(
                "session directory is shutting down".into(),
            ));
        }
        if actors.contains_key(&id) {
            return Err(CommitError::Conflict(
                "session actor already exists; join its old task before replacing it".into(),
            ));
        }
        let (commands, incoming) = mpsc::channel(COMMAND_CAPACITY);
        let (controls, control) = mpsc::channel(CONTROL_CAPACITY);
        let handle = SessionHandle {
            id,
            commands,
            controls,
        };
        let entry = Arc::new(ActorEntry {
            handle: handle.clone(),
            task: Mutex::new(None),
        });
        actors.insert(id, entry.clone());
        *entry.task.lock().await = Some(tokio::spawn(run_actor(
            writer,
            boot,
            instructions,
            incoming,
            control,
        )));
        Ok(handle)
    }

    pub async fn get(&self, id: SessionId) -> Option<SessionHandle> {
        self.actors
            .lock()
            .await
            .get(&id)
            .map(|entry| entry.handle.clone())
    }

    /// A timeout retains the join handle and write permit; a second actor cannot start.
    pub async fn stop_until(&self, id: SessionId, deadline: Instant) -> CommitResult<()> {
        let entry = tokio::time::timeout_at(deadline, self.actors.lock())
            .await
            .map_err(|_| CommitError::Unavailable("session directory is still held".into()))?
            .get(&id)
            .cloned()
            .ok_or_else(|| CommitError::NotFound("session actor".into()))?;
        let mut task = tokio::time::timeout_at(deadline, entry.task.lock())
            .await
            .map_err(|_| CommitError::Unavailable("another stop still owns this actor".into()))?;
        let Some(join) = task.as_mut() else {
            self.remove_stopped(id, &entry, deadline).await?;
            return Ok(());
        };
        if !join.is_finished() {
            let (reply, result) = oneshot::channel();
            if tokio::time::timeout_at(deadline, entry.handle.controls.send(Control::Close(reply)))
                .await
                .map_err(|_| CommitError::Unavailable("actor control queue did not drain".into()))?
                .is_ok()
            {
                let acknowledgement =
                    tokio::time::timeout_at(deadline, result)
                        .await
                        .map_err(|_| {
                            CommitError::Unavailable(
                                "session actor still owns its pending commits".into(),
                            )
                        })?;
                if let Ok(result) = acknowledgement {
                    result?;
                }
                // An earlier close may finish while this retry is queued. Its
                // join result, rather than a dropped duplicate reply, is authoritative.
            }
        }
        let joined = tokio::time::timeout_at(deadline, join)
            .await
            .map_err(|_| CommitError::Unavailable("session actor has not exited".into()))?;
        *task = None;
        self.remove_stopped(id, &entry, deadline).await?;
        joined
            .map_err(|error| CommitError::Unavailable(format!("session actor panicked: {error}")))?
    }

    async fn remove_stopped(
        &self,
        id: SessionId,
        entry: &Arc<ActorEntry>,
        deadline: Instant,
    ) -> CommitResult<()> {
        let mut actors = tokio::time::timeout_at(deadline, self.actors.lock())
            .await
            .map_err(|_| CommitError::Unavailable("session directory is still held".into()))?;
        // Another stop may already have removed it and a caller may have spawned its successor.
        if actors
            .get(&id)
            .is_some_and(|current| Arc::ptr_eq(current, entry))
        {
            actors.remove(&id);
        }
        Ok(())
    }

    pub async fn shutdown_until(&self, deadline: Instant) -> CommitResult<()> {
        self.closing.store(true, Ordering::Release);
        let ids: Vec<_> = tokio::time::timeout_at(deadline, self.actors.lock())
            .await
            .map_err(|_| CommitError::Unavailable("session directory is still held".into()))?
            .keys()
            .copied()
            .collect();
        let mut errors = Vec::new();
        for id in ids {
            if let Err(error) = self.stop_until(id, deadline).await {
                errors.push(format!("{id}: {error}"));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(CommitError::Unavailable(errors.join("; ")))
        }
    }
}

impl SessionHandle {
    pub fn id(&self) -> SessionId {
        self.id
    }
    pub async fn enqueue(
        &self,
        command: Command,
        input: Vec<UserContent>,
    ) -> CommitResult<CommitReceipt> {
        let (reply, result) = oneshot::channel();
        self.commands
            .send(CommandMessage::Enqueue {
                id: RunId::new(),
                command,
                input,
                reply,
            })
            .await
            .map_err(stopped)?;
        result.await.map_err(stopped)?
    }
    pub async fn start_next(&self) -> CommitResult<Option<(RunId, CommitReceipt)>> {
        let (reply, result) = oneshot::channel();
        self.commands
            .send(CommandMessage::StartNext { reply })
            .await
            .map_err(stopped)?;
        result.await.map_err(stopped)?
    }
    pub async fn finish(&self, run: RunId, status: RunStatus) -> CommitResult<CommitReceipt> {
        let (reply, result) = oneshot::channel();
        self.commands
            .send(CommandMessage::Finish { run, status, reply })
            .await
            .map_err(stopped)?;
        result.await.map_err(stopped)?
    }
    pub async fn cancel(&self, run: RunId) -> CommitResult<CommitReceipt> {
        let (reply, result) = oneshot::channel();
        self.controls
            .send(Control::Cancel { run, reply })
            .await
            .map_err(stopped)?;
        result.await.map_err(stopped)?
    }
    pub async fn snapshot(&self) -> CommitResult<Snapshot<SessionSnapshot>> {
        let (reply, result) = oneshot::channel();
        self.commands
            .send(CommandMessage::Snapshot(reply))
            .await
            .map_err(stopped)?;
        result.await.map_err(stopped)?
    }
}

fn stopped(error: impl std::fmt::Display) -> CommitError {
    CommitError::Unavailable(format!("session actor stopped: {error}"))
}

async fn finish(
    writer: &mut dyn SessionCommitter,
    run: RunId,
    status: RunStatus,
) -> CommitResult<CommitReceipt> {
    let snapshot = writer.snapshot().await?.data;
    let change = RunMachine::finish(&snapshot, run, status)?;
    writer
        .commit(SessionTransaction {
            expected_revision: snapshot.revision,
            command: None,
            changes: vec![change],
        })
        .await
}

async fn run_actor(
    mut writer: Box<dyn SessionCommitter>,
    boot: HostBootId,
    instructions: String,
    mut commands: mpsc::Receiver<CommandMessage>,
    mut controls: mpsc::Receiver<Control>,
) -> CommitResult<()> {
    loop {
        tokio::select! {
            biased;
            Some(control) = controls.recv() => match control {
                Control::Cancel { run, reply } => { let _ = reply.send(finish(writer.as_mut(), run, RunStatus::Stopped).await); }
                Control::Close(reply) => {
                    let stopped = async {
                        let snapshot = writer.snapshot().await?.data;
                        if let Some(run) = snapshot.runs.iter().find(|run| run.status == RunStatus::Active) {
                            finish(writer.as_mut(), run.id, RunStatus::Stopped).await?;
                        }
                        Ok(())
                    }.await;
                    if stopped.is_ok() { let _ = reply.send(Ok(())); return Ok(()); }
                    // Keep the actor and its permit alive when closing could not persist.
                    let _ = reply.send(stopped);
                }
            },
            Some(command) = commands.recv() => match command {
                CommandMessage::Enqueue { id, command, input, reply } => {
                    let result = async {
                        let snapshot = writer.snapshot().await?.data;
                        writer.commit(SessionTransaction { expected_revision: snapshot.revision, command: Some(command),
                            changes: vec![SessionChange::Enqueue { id, input }] }).await
                    }.await;
                    let _ = reply.send(result);
                }
                CommandMessage::StartNext { reply } => {
                    let result = async {
                        let snapshot = writer.snapshot().await?.data;
                        let Some((run, changes)) = RunMachine::start_next(&snapshot, boot, &instructions)? else { return Ok(None); };
                        let receipt = writer.commit(SessionTransaction { expected_revision: snapshot.revision, command: None, changes }).await?;
                        Ok(Some((run, receipt)))
                    }.await;
                    let _ = reply.send(result);
                }
                CommandMessage::Finish { run, status, reply } => { let _ = reply.send(finish(writer.as_mut(), run, status).await); }
                CommandMessage::Snapshot(reply) => { let _ = reply.send(writer.snapshot().await); }
            },
            else => return Ok(()),
        }
    }
}
