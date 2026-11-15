//! One read/validate/commit path shared by whole-file writes and targeted edits.
use crate::{
    storage::{
        SessionStore,
        conversation::file_changes::{self, MutationIdentity},
    },
    tools::{
        Invocation,
        core::{resolve_under_workspace_no_create_async, workspace_relative},
    },
    utils::text::stable_text_hash,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, Weak},
};
use tokio::sync::Mutex;

const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct FileMutationService {
    root: PathBuf,
    /// The root owns the evidence store; descendants inherit these exact tools.
    session: Option<SessionStore>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WriteArguments {
    pub path: String,
    pub content: String,
    #[serde(default = "allow_overwrite")]
    pub overwrite: bool,
    pub expected_hash: Option<String>,
}
fn allow_overwrite() -> bool {
    true
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EditArguments {
    pub path: String,
    pub edits: Vec<Replacement>,
    pub expected_hash: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Replacement {
    pub old_text: String,
    pub new_text: String,
}

// Shared across root runtimes as well as parent/child scopes. Dead weak entries
// are removed on acquisition, so opening new workspaces cannot grow it forever.
fn file_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<parking_lot::Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock();
    locks.retain(|_, value| value.strong_count() > 0);
    if let Some(lock) = locks.get(path).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(path.to_owned(), Arc::downgrade(&lock));
    lock
}

impl FileMutationService {
    pub fn new(root: impl Into<PathBuf>, session: Option<SessionStore>) -> Self {
        Self {
            root: root.into(),
            session,
        }
    }
    pub(super) async fn write(&self, args: WriteArguments, call: &Invocation) -> Result<Value> {
        ensure!(
            args.content.len() <= MAX_BYTES,
            "file content exceeds 16 MiB"
        );
        self.mutate(&args.path, args.expected_hash.as_deref(), call, |before| {
            ensure!(
                args.overwrite || before.is_none(),
                "File already exists: {}",
                args.path
            );
            Ok((args.content.clone(), 0))
        })
        .await
    }
    pub(super) async fn edit(&self, args: EditArguments, call: &Invocation) -> Result<Value> {
        ensure!(
            !args.edits.is_empty(),
            "edits must contain at least one replacement"
        );
        self.mutate(&args.path, args.expected_hash.as_deref(), call, |before| {
            let before = before.context("File not found; use write_file to create it")?;
            Ok((replace_original(before, &args.edits)?, args.edits.len()))
        })
        .await
    }
    async fn mutate(
        &self,
        requested: &str,
        expected_hash: Option<&str>,
        call: &Invocation,
        transform: impl FnOnce(Option<&str>) -> Result<(String, usize)>,
    ) -> Result<Value> {
        ensure!(!requested.trim().is_empty(), "path must not be empty");
        let path = resolve_under_workspace_no_create_async(&self.root, requested).await?;
        let lock = file_lock(&path);
        let _permit = lock.lock().await;
        // A symlink changed while awaiting the lock must not change its identity.
        ensure!(
            resolve_under_workspace_no_create_async(&self.root, requested).await? == path,
            "file target changed while waiting; retry"
        );
        let root = tokio::fs::canonicalize(&self.root).await?;
        let relative = workspace_relative(&root, &path);
        ensure!(
            !relative.split('/').any(|p| p == ".git"),
            "cannot mutate Git internal files"
        );
        if let Some(session) = &self.session {
            let internal = tokio::fs::canonicalize(session.root()).await?;
            ensure!(!path.starts_with(internal), "cannot mutate session storage");
        }
        let before = match tokio::fs::metadata(&path).await {
            Ok(meta) => {
                ensure!(meta.is_file(), "target must be a regular file");
                ensure!(meta.len() <= MAX_BYTES as u64, "file exceeds 16 MiB");
                Some(tokio::fs::read_to_string(&path).await?)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        if let Some(expected) = expected_hash {
            let expected = expected.trim();
            ensure!(!expected.is_empty(), "expected_hash must not be empty");
            if expected == ".missing" {
                ensure!(
                    before.is_none(),
                    "expected_hash was .missing but file already exists"
                );
            } else {
                let current = before
                    .as_deref()
                    .context("expected_hash was provided but file does not exist")?;
                ensure!(
                    stable_text_hash(current) == expected,
                    "expected_hash does not match current file content"
                );
            }
        }
        let (after, replacements) = transform(before.as_deref())?;
        ensure!(after.len() <= MAX_BYTES, "updated file exceeds 16 MiB");
        let unchanged = before.as_deref() == Some(after.as_str());
        let result = json!({
            "path": relative, "status": if unchanged { "unchanged" } else if replacements > 0 { "edited" } else { "written" },
            "chars": after.chars().count(), "bytes": after.len(), "replacements": replacements,
            "old_hash": before.as_deref().map(stable_text_hash), "content_hash": stable_text_hash(&after),
        });
        if unchanged {
            return Ok(result);
        }
        check_admission(call).await?;
        let identity = self
            .session
            .as_ref()
            .map(|_| {
                ensure!(
                    !call.agent_id.is_empty() && !call.run_id.is_empty(),
                    "tracked mutation requires an agent and Run"
                );
                let scope_id = match &call.admission {
                    Some(work) => work.agents()?.id().to_owned(),
                    None => call.run_id.clone(),
                };
                Ok::<_, anyhow::Error>(MutationIdentity {
                    mutation_id: uuid::Uuid::now_v7().to_string(),
                    scope_id,
                    run_id: call.run_id.clone(),
                    agent_id: call.agent_id.clone(),
                    invocation_id: call.invocation_id.clone(),
                    tool_name: call.tool_name.clone(),
                    path: relative,
                })
            })
            .transpose()?;
        if let (Some(session), Some(identity)) = (&self.session, &identity) {
            file_changes::prepare(
                session.conversation_pool(),
                identity,
                before.as_deref(),
                &after,
            )
            .await?;
        }
        let write = async {
            check_admission(call).await?;
            let path = path.clone();
            // No cancellation-select around this owned write: the runtime keeps
            // its ticket until the atomic replacement and settlement have ended.
            tokio::task::spawn_blocking(move || {
                atomic_write(&path, before.as_deref(), after.as_bytes())
            })
            .await?
        }
        .await;
        if let (Some(session), Some(identity)) = (&self.session, &identity) {
            loop {
                match file_changes::settle(
                    session.conversation_pool(),
                    &identity.mutation_id,
                    write.is_ok(),
                )
                .await
                {
                    Ok(()) => break,
                    Err(error) => {
                        call.progress("file_change_persistence_failed");
                        crate::error!(
                            "file mutation settlement failed; retaining ownership: {error:#}"
                        );
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                }
            }
            crate::events::notify::service_notify(
                crate::events::notify::ServiceNotification::DataChanged(
                    crate::events::event::DataChangedEvent::FileChanges {
                        session_id: session.session_id().to_owned(),
                        run_id: identity.scope_id.clone(),
                    },
                ),
            );
        }
        write?;
        Ok(result)
    }
}

async fn check_admission(call: &Invocation) -> Result<()> {
    ensure!(
        !call
            .stop_requested
            .as_ref()
            .is_some_and(|c| c.is_cancelled())
            && !call.scope.is_cancelled(),
        "file mutation cancelled before write"
    );
    if let Some(work) = &call.admission {
        work.wait_for_admission().await?;
    }
    Ok(())
}

fn atomic_write(path: &Path, before: Option<&str>, content: &[u8]) -> Result<()> {
    let parent = path.parent().context("file has no parent")?;
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    if let Ok(metadata) = std::fs::metadata(path) {
        temporary
            .as_file()
            .set_permissions(metadata.permissions())?;
    }
    temporary.write_all(content)?;
    temporary.as_file().sync_all()?;
    if let Some(before) = before {
        // Tracked writers are serialized. Recheck for untracked writers too;
        // arbitrary external processes cannot participate in our lock protocol.
        ensure!(
            std::fs::read(path)? == before.as_bytes(),
            "file changed outside the tool while preparing the write; read it again"
        );
        temporary.persist(path).map_err(|e| e.error)?;
    } else {
        temporary.persist_noclobber(path).map_err(|e| e.error)?;
    }
    // The visible replacement is committed. Directory sync failure must not
    // misclassify an already applied write as failed evidence.
    if let Err(error) = crate::storage::conversation::files::sync_directory(parent) {
        crate::error!("file replaced but directory sync failed: {error:#}");
    }
    Ok(())
}

fn replace_original(original: &str, edits: &[Replacement]) -> Result<String> {
    let mut ranges = Vec::with_capacity(edits.len());
    for (index, edit) in edits.iter().enumerate() {
        ensure!(
            !edit.old_text.is_empty(),
            "edits[{index}].old_text must not be empty; use write_file to create files"
        );
        let start = original.find(&edit.old_text).with_context(|| {
            format!("edits[{index}].old_text was not found in the original file")
        })?;
        // Advance one character, not the full match, to catch overlapping
        // occurrences such as "aa" in "aaa" without a quadratic scan.
        let next = start + edit.old_text.chars().next().unwrap().len_utf8();
        ensure!(
            !original[next..].contains(&edit.old_text),
            "edits[{index}].old_text matches more than once; include more context"
        );
        ranges.push((start, start + edit.old_text.len(), edit.new_text.as_str()));
    }
    ranges.sort_by_key(|r| r.0);
    for pair in ranges.windows(2) {
        ensure!(
            pair[0].1 <= pair[1].0,
            "edits overlap in the original file; combine them into one replacement"
        );
    }
    let mut updated = String::new();
    let mut offset = 0;
    for (start, end, replacement) in ranges {
        ensure!(
            updated
                .len()
                .saturating_add(start - offset)
                .saturating_add(replacement.len())
                <= MAX_BYTES,
            "updated file exceeds 16 MiB"
        );
        updated.push_str(&original[offset..start]);
        updated.push_str(replacement);
        offset = end;
    }
    updated.push_str(&original[offset..]);
    Ok(updated)
}

#[cfg(test)]
mod tests;
