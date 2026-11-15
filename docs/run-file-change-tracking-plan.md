# Controlled file mutation and task change tracking

Status: implemented. This document replaces the earlier run tracker sketch, whose
execution types and separate blob store predated the current Agent runtime.

## Tool boundary

Keep two model-facing tools with ordinary JSON Schema inputs:

```json
{"path":"src/main.rs","content":"complete file content","overwrite":true}
```

```json
{
  "path":"src/main.rs",
  "edits":[
    {"old_text":"exact original block","new_text":"replacement"},
    {"old_text":"another original block","new_text":""}
  ]
}
```

`write_file` creates files or completely rewrites them. `edit_file` only modifies
existing files. Its nonempty `edits` array is matched against one original file:

- every nonempty `old_text` must match exactly once, including overlapping occurrences;
- the ranges of different edits must not overlap or nest;
- replacement ordering does not change matching;
- all validation completes before one write;
- an empty `new_text` deletes the matched text;
- an empty `old_text` never creates a file;
- rejected batches and unchanged results produce no mutation evidence.

Both tools accept an optional `expected_hash` from `read_file`; `write_file` also
accepts `.missing` to require creation. The old top-level `old_string`,
`new_string`, and `replace_all` parameters are removed. No `patch_file` or second
editing protocol is introduced. Files must be UTF-8 and at most 16 MiB.

## Shared mutation service

`tools/base/file_mutation.rs` owns `FileMutationService`. Tool executors only decode
arguments and select whole-file writing or targeted replacement.

The service resolves a canonical workspace path, acquires a process-wide per-path
lock, reads and validates the original file, computes the desired contents, saves
evidence, atomically replaces the file, and settles the evidence. Existing file
permissions are preserved. A final content check rejects intervening external
changes; missing-file publication uses no-clobber semantics. Arbitrary external
programs do not participate in the service's lock protocol, so there is no claim
of transactional isolation against arbitrary simultaneous external writes.

File locks are shared across root sessions as well as parent/child agents. The
lock registry holds weak references and removes unused entries. Unrelated files
need no shared long-lived state lock. The service protects session storage from
being overwritten by its own workspace tools.

Root tool assembly binds the service to the root `SessionStore`. Descendants
inherit the same `Arc<Tool>` instances, including that service. Each mutation
records the actual calling Agent, Run, invocation, and tool, while `scope_id` is
the root task's Run ID from `WorkContext`. This gives one durable parent/child
summary without moving conversation messages between session databases.

## Durable evidence

Conversation schema v5 adds `file_mutations`, separate from `messages`:

- append position and immutable mutation identity;
- root task, actual Agent/Run/invocation/tool identities;
- canonical workspace-relative path;
- optional before-file ID and required after-file ID;
- `prepared`, `applied`, or `failed` state and recording time.

Snapshots reuse the existing content-addressed `FileStore` and `files` table.
They do not enter model context or the public conversation-attachment endpoint.
GC and ZIP export retain both snapshot references. Existing v3/v4 databases
upgrade without rewriting dialogue; old archives upgrade before validation.

The publication order is:

1. Under the FileStore fence, publish immutable before/after bytes.
2. Commit a `prepared` row that references those bytes.
3. Recheck cancellation/admission and perform one atomic workspace replacement.
4. Settle the row as `applied` or `failed`.
5. Emit a lightweight `FileChanges {session_id, run_id}` notification.

The supervised tool worker retains responsibility through the replacement and
settlement even when its caller stops waiting. Failed settlement is retried under
that ownership. Cancellation before the write cannot start a new filesystem
mutation. A process crash can leave a prepared row; queries report it as
unconfirmed and exclude its intended content from the diff. Reading history
never guesses that an unfinished operation happened or replays a write.

Evidence becomes immutable after settlement. Repeated identical settlement is
idempotent; contradictory settlement fails.

## Net changes and external edits

For one task/path, consecutive applied records are combined only when the next
before-file ID equals the preceding after-file ID. A continuous chain is diffed
from its first before-image to its last after-image. Returning to identical bytes
removes that chain from the visible net change. Creating an empty file remains a
creation, even with zero line changes.

A broken hash chain starts another segment. The UI identifies this interruption
and displays each recorded segment separately. The unrecorded transition is never
included in tracked additions/deletions. Multiple segments still count as one
changed file. Later task or external writes cannot alter a historical diff.

`similar` supplies bounded-time line comparison. File counts and line totals are
derived from snapshot pairs, never summed from individual intermediate edits.
Diff previews are limited to 512 KiB and explicitly report truncation.

## Query and UI boundary

Application/API operations:

- `file_changes {sessionId, runIds?}` returns task/file metadata and net counts;
- `file_change_diff {sessionId, runId, path}` reads persisted snapshot pairs.

The path parameter selects recorded metadata; it never reads an arbitrary live
filesystem path. Child session requests resolve their owning root store.

The timeline includes each record's `run_id` in presentation metadata. Sidecar
subscribes before its initial query, requests changes only for loaded task IDs,
and renders a card below each task's last loaded item. Expanded cards and the
selected diff belong to the session view, so appended messages and virtual row
recycling cannot close an open diff. Cards remain readable
after completion or failure. File rows open a lazy diff dialog with keyboard
focus containment, Escape/close controls, interruption and truncation notices.
File-change invalidations and websocket reconnection refresh authoritative data.
Session switches invalidate in-flight reads.

Only `write_file` and `edit_file` participate. Scripts, terminal commands,
`delete_path`, MCP, IDEs and filesystem watchers are outside this controlled audit.
Undo is not exposed in this implementation; adding it requires current-content
conflict checks before applying a stored inverse.

## Implementation map and validation

- `crates/dolores-infra/src/tools/base/file_mutation.rs`: mutation engine.
- `crates/dolores-infra/src/tools/base/{write_file,edit_file}.rs`: tool contracts.
- `crates/dolores-infra/src/storage/conversation/file_changes.{rs,sql}`: evidence
  and snapshot-derived queries.
- `crates/dolores-server/src/application/file_changes.rs`: session ownership.
- `apps/sidecar/src/features/chat/{fileChangesState.svelte.ts,RunFileChangesCard.svelte,FileChangeDiffDialog.svelte}`:
  query lifecycle and task cards.

Tests cover batch original-position semantics, uniqueness/overlap/UTF-8/CRLF,
no-op and rejected operations, expected hashes, concurrent roots, alias identity,
permissions, cancellation, unconfirmed evidence, broken chains, net reverts,
archive/GC durability and v4 upgrades. The server cooperation test dispatches a
real child `write_file` and parent `edit_file` through a mocked Responses model,
then verifies one root summary and both actual caller identities. Browser tests
cover live invalidation, historical cards, lazy diff loading and reconnection.
