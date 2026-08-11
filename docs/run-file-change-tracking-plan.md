# Run-Scoped Controlled Tool File Change Tracking Plan

## Goal

Track the net file changes produced by explicitly instrumented workspace tools during one agent
run, persist those changes with the session, and let Sidecar show a live summary and a durable
per-file diff after the run finishes.

The first user-visible result should provide:

- a live `files changed`, `lines added`, and `lines deleted` summary for the active run;
- a durable list of files changed by that run;
- an on-demand diff for each tracked text file after later runs have changed the workspace again;
- correct results when one tracked file is edited several times, deleted, recreated, or reverted
  during the same run;
- useful partial results when a run is stopped or fails after completing one or more file writes.

This feature is deliberately a controlled-tool audit, not a complete workspace monitor. It records
only mutations reported by tools that integrate with `RunChangeTracker`.

## Scope

### Initially Supported Tools

The first implementation instruments these built-in workspace tools:

- `write_file`;
- `edit_file`;
- `apply_patch`, including add, update, delete, and explicit move operations;
- `delete_path`, including the regular files contained by a recursive directory deletion.

Support is an explicit allowlist. A tool is tracked only after its mutation path has been audited
and integrated with the tracker API. `ToolHandler::side_effect()` must not automatically opt a tool
in because `SideEffect::Write` is a conservative external-side-effect classification, not a claim
that the tool writes workspace files.

### Non-Goals

The initial implementation does not attempt to detect or attribute changes made by:

- `shell_command`, command-line formatters, build scripts, or other child processes;
- MCP tools, computer-control tools, or arbitrary third-party tools;
- the user or an IDE while an agent run is active;
- filesystem watchers, Git baseline snapshots, or periodic workspace scans;
- writes outside the configured workspace root;
- a parent run indirectly through a child agent's separately owned run.

The first implementation also does not provide undo. Durable before/after snapshots are designed
so a later conflict-checked undo feature can be added without changing the storage contract.

Sidecar must describe the data as tracked or recorded changes, not as a guaranteed list of every
workspace change during the run.

## Current State

`AgentManager` already creates one unique `run_id` for each managed request and sends matching run
state notifications. The id is passed through:

```text
AgentManager
  -> AutonomousAgent::run_with_stop
  -> ExecutionAgent::run_with_stop
  -> ToolInvocationContext
```

`AutonomousAgent::run_with_stop` may invoke `ExecutionAgent::run_with_stop` more than once for the
same run when context reset or recovery is required. Therefore `ExecutionAgent` is not the correct
owner for tracker construction.

`SessionStore` already owns the per-session root directory and `conversation.db`. The database is
the appropriate location for run metadata, while potentially larger file snapshots should remain
filesystem blobs referenced by the database.

The supported file tools already resolve paths under the workspace and inspect file contents before
writing. `apply_patch` additionally builds a complete virtual result before its first filesystem
mutation. These are reliable hook points for capturing a pre-mutation state without monitoring the
entire workspace.

## Design Principles

1. One tracker instance owns one `run_id`.
2. The tracker lives across all execution turns and context epochs belonging to that run.
3. Only explicitly instrumented tools report file mutations.
4. The tracker computes net changes from snapshots; tools do not report line counts.
5. The first observed state and latest committed state are both durable.
6. A run result returns a summary value, never the tracker object itself.
7. Database state is authoritative; notifications are emitted only after it is queryable.
8. Failure or cancellation does not discard already recorded changes.
9. Paths are normalized workspace-relative identities before entering tracker state.
10. A file restored to its initial contents is removed from the net-change result.

## Run Lifecycle

### Tracker Construction

Create the tracker once in `AutonomousAgent::run_with_stop`, after input preparation succeeds and
before the first call to `ExecutionAgent::run_with_stop`:

```rust
let tracker = RunChangeTracker::start(RunChangeTrackerOptions {
    session_id: self.id().to_string(),
    run_id: run_id.clone(),
    workspace_root: self.inner.workspace_root.clone(),
    session_root: self.inner.session_store.root().to_path_buf(),
    pool: self.inner.session_store.conversation_pool().clone(),
}).await?;
```

`AutonomousAgent::Inner` should retain `workspace_root`, since tracker construction needs the same
root used to build the tool registry.

The tracker is an `Arc<RunChangeTracker>` and is passed to every execution attempt for the same
run. A context reset increments `epoch` but does not create a new tracker or run-change record.

### Execution Propagation

Add an optional tracker to `ToolInvocationContext`:

```rust
#[derive(Clone)]
pub struct ToolInvocationContext {
    // Existing fields...
    pub change_tracker: Option<Arc<RunChangeTracker>>,
}
```

`ToolInvocationContext::for_tool` sets it to `None`. This preserves standalone tool tests and tools
executed outside an agent run. `ExecutionAgent::execute_tool_call` clones the current run tracker
into each invocation context.

The tracker must be passed as an argument to `ExecutionAgent::run_with_stop`; it must not become
mutable current-run state stored permanently on `ExecutionAgent` because an `ExecutionAgent` is
reused by successive runs.

### Finalization

`AutonomousAgent::run_with_stop` explicitly finalizes the tracker on every normal return path:

- completed response;
- stop requested;
- maximum turns reached;
- non-recoverable error;
- recovery failure.

Finalization refreshes every known path from disk, persists its final snapshot, commits the final
summary/status, and then returns. The manager's terminal run-state notification is already sent
after `AutonomousAgent::run_with_stop` returns, so successful finalization naturally precedes the
terminal UI event.

Rust async destruction cannot perform awaited persistence. Do not rely on `Drop` for correctness.
Persist pre-images and intermediate after-images incrementally so a process crash leaves a durable
`tracking` record rather than losing all evidence. A record left in `tracking` after restart is
reported as incomplete; the first version does not reconstruct it automatically because current
workspace contents may belong to a later run.

## Tracker API

Tools should use a mutation batch rather than separately calling a loose `before` and `after` API:

```rust
pub struct MutationTarget {
    pub path: PathBuf,
    pub operation: MutationOperation,
}

pub enum MutationOperation {
    Write,
    Delete,
    MoveTo { destination: PathBuf },
}

impl RunChangeTracker {
    pub async fn begin_mutation(
        self: &Arc<Self>,
        tool_call_id: &str,
        tool_name: &str,
        targets: Vec<MutationTarget>,
    ) -> anyhow::Result<MutationBatch>;
}

impl MutationBatch {
    pub async fn finish_from_disk(self) -> anyhow::Result<RunChangeSummary>;
}
```

`begin_mutation` performs all validation and persists every required before-image before the tool's
first write. It returns a batch containing per-path mutation permits. The tool then performs its
normal operation and calls `finish_from_disk` on both success and partial-write error paths.

If a tool fails after `begin_mutation` but before it can finish the batch, run finalization refreshes
all paths registered by that batch. Validation failures and expected-hash mismatches must happen
before `begin_mutation`, so rejected no-op calls do not appear as changes.

### Path Identity

The tool passes the resolved filesystem path it is actually going to mutate. The tracker:

1. verifies that the path remains under its canonical workspace root;
2. normalizes Windows verbatim prefixes and path separators;
3. converts it to a workspace-relative path for storage and display;
4. rejects `.git` and the session's own internal storage if either is under the workspace;
5. uses the normalized relative path as the per-run lookup key.

Aliases that resolve to the same canonical target must share one internal file lock and one change
record.

### Moves

`apply_patch` supplies explicit source/destination pairs. Preserve move identity instead of
presenting an unchanged moved file as a full delete plus full add.

The durable record carries both `original_path` and `current_path`. A move followed by edits remains
one record. A move with identical before/after content has zero added and deleted lines. The initial
release does not infer renames for independent delete/add operations.

## Net Change Semantics

For each file identity, retain:

- the state before the first tracked mutation;
- the state after the latest completed tracked mutation;
- the first and last contributing tool call ids;
- original and current paths;
- a monotonically increasing per-run revision.

After every mutation batch, derive the current change kind:

| Before | After | Path Changed | Result |
| --- | --- | --- | --- |
| missing | present | no | `added` |
| present | missing | no | `deleted` |
| present | present, different bytes | no | `modified` |
| present | present | yes | `renamed` |
| equal bytes | equal bytes | no | no net change |
| missing | missing | any | no net change |

Line additions and deletions are always computed between the run's first before-image and latest
after-image. Never sum values reported by individual edits. This guarantees that:

- editing the same line three times counts only its final net change;
- adding and then deleting a new file produces no final change;
- deleting and recreating an original file with identical bytes produces no final change;
- reverting a modified file reduces the live total and removes it from the final list.

Use a dedicated Rust text-diff library with a deterministic line algorithm. The implementation
should add one small dependency rather than maintaining a custom diff algorithm. Snapshots remain
raw bytes; line statistics are available only when both relevant states are valid UTF-8 text.

For binary files, the tracker records the file and byte sizes but stores `additions` and `deletions`
as `NULL`. Binary files contribute to `file_count`, not line totals.

Introduce a conservative snapshot limit, initially 16 MiB per file. A larger file is recorded with
hash, size, and `snapshot_status = 'too_large'`, but no durable content or line diff. The UI must
show that its diff is unavailable instead of treating it as an empty diff.

## Storage Layout

Store immutable content-addressed blobs under the session root:

```text
<session>/changes/
  blobs/
    ab/
      <remaining-sha256>
```

Hashing the raw bytes provides deduplication across files and runs in the same session. Splitting
the first two hash characters avoids very large flat directories. Blob writes use a temporary file
in the same directory followed by an atomic rename.

The safe persistence order is:

1. hash the content;
2. atomically create the blob if it is absent;
3. begin a SQLite transaction;
4. upsert the file record and run summary;
5. commit;
6. emit the change notification.

A crash may leave an unreferenced blob, which is safe and can be garbage-collected later. A
database row must never reference a blob that has not been fully written.

## Database Schema

Add the tables to the per-session schema initialized by `create_agent_schema`.

```sql
CREATE TABLE agent_run_changes (
    run_id TEXT PRIMARY KEY NOT NULL,
    status TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    file_count INTEGER NOT NULL DEFAULT 0,
    additions INTEGER NOT NULL DEFAULT 0,
    deletions INTEGER NOT NULL DEFAULT 0,
    binary_file_count INTEGER NOT NULL DEFAULT 0,
    unavailable_diff_count INTEGER NOT NULL DEFAULT 0,
    started_at TEXT NOT NULL,
    finished_at TEXT
);

CREATE TABLE agent_run_file_changes (
    change_id TEXT PRIMARY KEY NOT NULL,
    run_id TEXT NOT NULL,
    original_path TEXT NOT NULL,
    current_path TEXT NOT NULL,
    change_kind TEXT NOT NULL,
    before_blob_hash TEXT,
    after_blob_hash TEXT,
    before_content_hash TEXT,
    after_content_hash TEXT,
    before_size INTEGER,
    after_size INTEGER,
    additions INTEGER,
    deletions INTEGER,
    is_binary INTEGER NOT NULL DEFAULT 0,
    snapshot_status TEXT NOT NULL DEFAULT 'available',
    first_tool_call_id TEXT NOT NULL,
    last_tool_call_id TEXT NOT NULL,
    first_tool_name TEXT NOT NULL,
    last_tool_name TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    FOREIGN KEY(run_id) REFERENCES agent_run_changes(run_id) ON DELETE CASCADE
);

CREATE INDEX idx_agent_run_file_changes_run_path
    ON agent_run_file_changes(run_id, current_path);
```

Valid run-change statuses are `tracking`, `completed`, `stop_requested`, `max_turns`, `failed`, and
`incomplete`. Valid change kinds are `added`, `modified`, `deleted`, and `renamed`.

The session database already supplies the session boundary, so duplicating `session_id` in these
tables is unnecessary. CoreService and Sidecar commands still require `session_id` to locate the
correct session store before querying by `run_id`.

When a file returns to no net change, delete its `agent_run_file_changes` row and recompute the run
summary in the same transaction. Summary values must be derived from the current durable file rows
or from the exact in-memory state being committed; they must never drift through unchecked
increment/decrement arithmetic.

## Supported Tool Integration

### write_file

Perform argument validation, path resolution, overwrite checks, and expected-hash validation first.
Immediately before directory creation or `tokio::fs::write`:

1. begin one `Write` mutation target;
2. write the file;
3. finish the batch from disk;
4. return the existing tool result.

If the filesystem write returns an error, attempt to finish the batch before returning the tool
error because truncation or a partial write may already be visible.

### edit_file

Resolve all no-op and validation cases before tracker registration. Begin tracking only after the
replacement count and final content have been computed and immediately before the write.

The tracker reads the authoritative before state. Existing `old_hash` and `content_hash` tool
result fields remain diagnostics and are not used to calculate run totals.

### apply_patch

Keep the existing all-hunks virtual evaluation before the first mutation. Extend the executor so it
can provide the tracker with:

- every source and destination path;
- exact move pairs;
- the already loaded original bytes when available.

Persist the complete mutation batch before applying writes or deletes. After all operations, finish
the batch once so a multi-file patch emits one coherent summary revision and one UI notification.
On a partial execution error, finish every registered target from its actual disk state before
returning.

### delete_path

Dry runs never register changes. After target expansion and safety validation, enumerate regular
files below recursive directory targets. Begin one batch for all files before deleting the first
target. Empty directories are not represented as file changes.

Respect the existing deletion limit. Symlinks and non-regular entries require an explicit audited
policy before they are tracked; the first implementation may reject them from tracking while
preserving the existing tool behavior.

## Concurrency

Tool calls may execute concurrently. Tracker correctness cannot rely only on current
`parallel_safe` declarations.

Use a short-lived global state lock for path-to-change identity lookup and one async lock per file
identity. `begin_mutation` acquires multiple file locks in sorted normalized-path order to prevent
deadlocks. A `MutationBatch` owns those permits until `finish_from_disk` completes.

This serializes tracked mutations to the same file while allowing unrelated files to proceed in
parallel. It also guarantees that the first before-image is captured exactly once.

Database updates for one mutation batch occur in one transaction and increment `revision` once.
The notification contains that committed revision, allowing Sidecar to reject late events.

## Result And Notification Contracts

Extend `AgentRunResult` with a serializable summary value:

```rust
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunChangeSummary {
    pub run_id: String,
    pub revision: i64,
    pub file_count: usize,
    pub additions: usize,
    pub deletions: usize,
    pub binary_file_count: usize,
    pub unavailable_diff_count: usize,
}

pub struct AgentRunResult {
    pub status: AgentRunStatus,
    pub final_answer: String,
    #[serde(default)]
    pub changes: RunChangeSummary,
}
```

The summary is a convenience for synchronous callers such as subagent orchestration. The session
database remains authoritative, especially for failed runs that currently return `AgentRunError`
instead of `AgentRunResult`.

Add a committed data-change event:

```rust
DataChangedEvent::AgentRunChanges {
    session_id: String,
    run_id: String,
    revision: i64,
    file_count: usize,
    additions: usize,
    deletions: usize,
}
```

Emit at most once per mutation batch and once for finalization if it changes the durable state.
There is no need for a filesystem-event debounce because uninstrumented filesystem changes do not
enter the tracker.

## CoreService And Sidecar Queries

Add read-only CoreService methods and corresponding Tauri commands:

```text
get_run_change_summary(session_id, run_id)
list_run_file_changes(session_id, run_id)
get_run_file_diff(session_id, run_id, change_id, context_lines)
```

`list_run_file_changes` returns metadata and line counts, not blob contents. `get_run_file_diff`
loads the durable before/after blobs and computes a bounded unified diff on demand. Bound requested
context lines and response bytes so a large diff cannot block the Sidecar event loop or allocate an
unbounded renderer payload.

The diff response should distinguish:

- text diff available;
- binary file changed;
- snapshot omitted because the file was too large;
- referenced blob missing or corrupt.

Do not read the current workspace file to render historical changes. Historical diff correctness
depends only on the two persisted snapshots.

## Sidecar State And UI

Track run-change summaries by `(sessionId, runId)`, using the same run ownership rules already used
for agent run state and plans.

While a run is active:

- apply only events with a newer `revision`;
- show nothing until `file_count > 0`;
- update totals after each committed mutation batch;
- keep the layout dimensions stable as digit counts grow.

After the run ends:

- retain the summary with the run's final answer/timeline projection;
- expand on demand to load the durable file list;
- request an individual diff only when its file row is opened;
- show added/deleted counts for text files and a neutral changed marker for binary/unavailable files.

The UI text should say `tracked files` or `recorded changes` in detailed/diagnostic surfaces. It
must not imply that shell, MCP, child-process, or user edits were audited.

A child agent creates and persists its own tracker under its own session and run id. Parent-run
aggregation is a later feature; the initial Sidecar view may link to the child session rather than
merging child changes into the parent totals.

## Failure Semantics

- A rejected tool call that performs no mutation creates no file row.
- A tool error after mutation begins records the actual final disk state when possible.
- Failure to persist a before-image aborts the tracked tool mutation before its first write. This is
  required for durable review correctness.
- Failure to persist an after-image does not rewrite the tool result as success; it surfaces a
  tracking error and leaves the run record incomplete.
- A missing file during final refresh is interpreted as deleted only if that path was already a
  registered mutation target.
- Tracker failures must never cause an unregistered workspace scan.
- A process crash leaves `status = 'tracking'`; startup exposes it as incomplete rather than
  guessing a final state.
- Blob corruption is reported per file and does not prevent other run changes from loading.

The initial implementation treats tracking persistence as part of supported file-tool correctness.
If the before snapshot cannot be secured, the tool must not mutate the file and silently continue,
because that would produce a successful write that the feature claims to track but cannot review.

## Retention And Security

Snapshots may contain source code or secrets present in workspace files. Keep blobs inside the
existing session storage trust boundary and do not expose their absolute paths through Sidecar IPC.

The first implementation retains snapshots for the lifetime of the session. Add metrics for total
blob bytes and unreferenced blobs before introducing automatic cleanup. A later garbage collector
may remove blobs not referenced by any `agent_run_file_changes` row.

Deleting a session must delete its change blobs with the rest of the session directory. Export or
backup behavior should treat `conversation.db` and `changes/blobs` as one consistency unit.

## Implementation Phases

### Phase 1: Domain, Schema, And Blob Store

1. Add run-change domain types and status/change-kind enums.
2. Add the two per-session tables and indexes to `create_agent_schema`.
3. Implement atomic content-addressed blob writes and verified blob reads.
4. Implement UTF-8/binary classification and deterministic net line statistics.
5. Add fresh-schema, CRUD, deduplication, corruption, and size-limit tests.

### Phase 2: Tracker Lifecycle

1. Add `workspace_root` to `AutonomousAgent::Inner`.
2. Start one tracker per `AutonomousAgent::run_with_stop` invocation.
3. Pass it explicitly through every `ExecutionAgent::run_with_stop` attempt.
4. Add it to `ToolInvocationContext` as an optional `Arc`.
5. Finalize completed, stopped, max-turn, and error exits before manager terminal notification.
6. Add tests proving a context reset preserves one tracker and one run record.

### Phase 3: Controlled Tool Integration

1. Instrument `write_file` and `edit_file` after their validation/no-op paths.
2. Add multi-target and move-aware integration to `apply_patch`.
3. Add recursive regular-file integration to `delete_path`.
4. Verify failed and partially failed mutations refresh their registered targets.
5. Verify uninstrumented tools produce no tracker rows.

### Phase 4: Notifications And Query Surface

1. Add `AgentRunChanges` data-change notifications after committed revisions.
2. Expose summary, file-list, and bounded on-demand diff CoreService methods.
3. Add Tauri request/response types and commands.
4. Add `RunChangeSummary` to `AgentRunResult` with a serde default.
5. Verify failed-run records remain queryable even without an `AgentRunResult`.

### Phase 5: Sidecar Presentation

1. Add revision-aware run summary state.
2. Render compact live totals for the active run.
3. Attach the final summary to the corresponding run/timeline result.
4. Lazy-load file rows and individual diffs.
5. Add binary, unavailable, loading, empty, and error states.
6. Verify the view in the main Sidecar and detached session window.

### Phase 6: Hardening

1. Add blob-reference consistency diagnostics and orphan cleanup tooling.
2. Add storage-size metrics and retention policy hooks.
3. Exercise concurrent mutations, move chains, cancellation, and process-restart fixtures.
4. Document the explicit tool coverage list next to the tracker module.

## Testing Strategy

### Tracker Unit Tests

- first mutation stores exactly one before blob;
- repeated writes update the after blob and report only net line changes;
- add then delete produces no final file row;
- modify then restore produces no final file row and decreases live totals;
- delete then recreate with different content reports one modified file;
- explicit move preserves identity and reports zero lines when content is unchanged;
- move plus edit reports the new path and content delta;
- binary snapshots report no line statistics;
- oversized files report unavailable diff without reading unbounded content;
- two concurrent batches targeting the same canonical file serialize correctly;
- multi-path lock acquisition remains deadlock-free;
- blobs deduplicate by SHA-256 and corrupt blobs fail verification.

### Database Tests

- fresh session schema contains both tables and the expected foreign key/indexes;
- a run row exists even when it finishes with zero changes;
- file-row and summary revisions commit atomically;
- a reverted file row is deleted and totals return to zero;
- deleting a run cascades its file rows;
- a tracking row left by a simulated crash is returned as incomplete;
- historical before/after hashes round-trip without reading the workspace.

### Tool Integration Tests

- successful `write_file`, `edit_file`, `apply_patch`, and `delete_path` calls produce expected
  durable records;
- expected-hash failures and dry runs produce no records;
- a multi-file patch produces one revision and one aggregate notification;
- recursive deletion captures all eligible regular files before deletion;
- a write error after registration records any actual partial state;
- `shell_command` changes are intentionally absent from tracker results;
- a tool invocation with `change_tracker = None` preserves existing behavior.

### Lifecycle Tests

- all execution turns for one run share a tracker;
- context reset keeps the same run-change record;
- successive user inputs create distinct run-change records;
- completed, stopped, max-turn, and failed runs persist the correct final status;
- finalization completes before the terminal run-state notification;
- a child agent writes only to its own session/run change record.

### Sidecar Tests

- stale revisions cannot overwrite a newer live total;
- a zero-change run does not display a change panel;
- expanding a finished run loads its durable file list;
- opening a file requests and renders its historical snapshot diff;
- a later run changing the same workspace file does not alter an earlier run's diff;
- binary and oversized-file rows do not display fabricated line counts;
- a failed run retains its recorded changes for review.

## Acceptance Criteria

The first implementation is complete when:

1. Each `AutonomousAgent::run_with_stop` creates at most one durable tracker for its `run_id`.
2. `write_file`, `edit_file`, `apply_patch`, and `delete_path` persist reviewable net changes.
3. Repeated edits and reversions produce correct net file and line totals.
4. Both before and after snapshots make an old run's diff independent of current workspace state.
5. Live totals are emitted only after the matching database revision commits.
6. Completed, stopped, max-turn, and failed runs retain their recorded changes.
7. Context reset does not split one run's tracked changes.
8. Uninstrumented tools, including `shell_command`, are explicitly outside the result and tests
   preserve that boundary.
9. Sidecar does not claim the result is a complete workspace audit.
10. Existing tool behavior is unchanged when no tracker is present.

## Expected Files

The implementation will primarily touch:

- `crates/dolores-core/src/agent/autonomous.rs`;
- `crates/dolores-core/src/agent/execution.rs`;
- `crates/dolores-core/src/agent/manager.rs`;
- `crates/dolores-core/src/tools/core/registry.rs`;
- `crates/dolores-core/src/tools/base/write_file.rs`;
- `crates/dolores-core/src/tools/base/edit_file.rs`;
- `crates/dolores-core/src/tools/base/apply_patch/`;
- `crates/dolores-core/src/tools/base/delete_path.rs`;
- new run-change tracker, blob-store, database model, and CRUD modules;
- `crates/dolores-core/src/database/model/mod.rs`;
- `crates/dolores-core/src/service/event.rs` and `service/notify.rs`;
- `apps/sidecar/src-tauri/src/commands.rs`;
- Sidecar run/timeline state and presentation modules;
- focused Rust and Sidecar tests.

## Recommended First Milestone

Implement Phases 1 through 3 before adding UI. This establishes the durable contract and verifies
that controlled file tools capture correct before/after state under one run. Then add notifications,
queries, and Sidecar presentation against stable persisted data.

Do not add filesystem watchers or command parsing as part of this milestone. If broader coverage is
requested later, it should be designed as a separate workspace-observation layer rather than
weakening the explicit guarantees of the controlled-tool tracker.
