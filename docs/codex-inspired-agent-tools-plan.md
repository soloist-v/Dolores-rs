# Codex-Inspired Agent Tools Plan

> The model-facing `tool_discovery` lifecycle below is superseded by
> [Agent-managed MCP services](mcp-management.md). The shared directory and
> immutable tool identity remain in use.


Status: implemented on 2026-07-25. Targeted integration and UI build verification passed; broader
regression coverage remains ongoing with the repository test suite.

## Implementation Status

- Shared registry, deferred MCP discovery, validated registration, global catalog, and proactive
  context reset are implemented.
- `request_user_input` uses the session database as its only coordination state, with conditional
  terminal transitions, one-second handler/UI polling, CoreService commands, notifications, and
  Sidecar controls.
- `update_plan` persists versioned current snapshots and is rendered by Sidecar.
- MCP resource list/template/read tools operate only on servers activated through
  `tool_discovery`, use bounded aggregate pagination, and materialize large/binary content as
  private artifacts.
- `shell_command` streams both output pipes to artifacts, returns bounded structured excerpts, and
  terminates timed-out process trees; terminal tails expose the same offset, size, truncation, and
  path fields.

## Summary

Dolores should introduce six Codex-inspired capabilities, adapted to the architecture that already
exists instead of copied as standalone handlers:

1. explicit deferred-tool lifecycle through `tool_discovery`;
2. structured human clarification through `request_user_input`;
3. durable agent plans through `update_plan`;
4. MCP resource access through `list_mcp_resources`, `list_mcp_resource_templates`, and
   `read_mcp_resource`;
5. bounded, structured process output for the existing `shell_command` and `terminal` tools;
6. threshold-gated context rollover through `new_context`.

These are six capability tracks, not six new public function names. MCP resources expand into three
public tools, while structured process output upgrades existing tools and must not introduce another
shell implementation.

The implementation should preserve the current ownership model:

```text
AgentFactory
  -> creates builtin and control tools in one shared runtime registry
  -> never connects MCP servers during Agent creation

ExecutionAgent
  -> snapshots currently registered schemas before each model request
  -> lets tool_discovery load and unload MCP schemas
  -> executes ordinary tools
  -> coordinates control tools that can pause or mutate agent state

ToolDiscovery
  -> owns GlobalToolCatalogStore and McpSessionRuntime
  -> mutates ToolInvocationContext.tool_registry after I/O completes

CoreService
  -> is the only UI-facing query and command boundary
  -> owns the global tool directory and MCP registration lifecycle
  -> publishes notifications only after durable state is queryable

Sidecar
  -> renders plans and input requests from CoreService queries
  -> treats notifications as refetch hints
```

## Goals

- Reduce prompt size when many MCP or extension tools are installed.
- Make Agent creation independent of MCP process startup and `tools/list` latency.
- Let the Agent explicitly inspect, load, and unload deferred schemas.
- Give the agent a first-class way to request decisions it cannot safely infer.
- Make current execution plans durable and independently renderable.
- Expose the MCP resource protocol instead of treating every MCP capability as a tool call.
- Prevent command output from consuming unbounded memory or model context.
- Let the agent create a self-contained checkpoint before context exhaustion and continue in a new
  epoch without discarding the Recovery fallback.
- Reuse the current tool catalog, session database, notification, terminal, and CoreService systems.

## Non-Goals

- No port of Codex approval, sandbox, hook, or permission infrastructure.
- No second shell runtime and no `exec_command`/`write_stdin` clone; Dolores already has
  `shell_command` and the more capable persistent `terminal` tool.
- No model-triggered reset before the runtime threshold is reached. Recovery remains the fallback
  for provider and hard-limit failures.
- No vector database requirement for tool discovery.
- No semantic search over the contents of MCP resources.
- No attempt to resume an in-flight waiting future after process restart.
- No hidden UI-owned state. Durable plan and input-request state belongs to Core.

## Current Baseline

Dolores already has most of the required building blocks:

- `AgentFactory` builds a session `ToolRegistry` and synchronizes presentation metadata to the
  session-scoped `tool_catalog` table.
- `ToolRegistry` owns live `Box<dyn ToolHandler>` values and can produce model tool definitions.
- `ToolHandler` already exposes origin, icons, emoji, side-effect, idempotency, model capabilities,
  and parallel-safety metadata.
- `ExecutionAgent` constructs the model tool list before each request and executes tool-call batches.
- `CoreService` and `ServiceNotification` are the UI query and notification boundaries.
- `terminal` already supports persistent PTY processes, offsets, bounded tail reads, waits, input,
  status, resize, and stop operations.
- `shell_command` already returns JSON but reads complete stdout/stderr into memory before truncating.
- MCP clients are currently retained indirectly by registered `McpTool` handlers; the manager does
  not expose a session-level resource runtime.
- `ModelProfile` contains context and completion limits, while the execution loop receives provider
  usage after each model response.

The work should extend these components rather than add parallel subsystems.

## Capability Classification

| Capability | Public surface | Runtime owner | Durable state | Execution behavior |
| --- | --- | --- | --- | --- |
| Tool discovery | `tool_discovery` | global directory + `ExecutionAgent` | server and tool metadata | searches, lists, loads, or unloads MCP tools |
| User clarification | `request_user_input` | session database + `ExecutionAgent` | request and answer | polls until answered, stopped, or expired |
| Agent plan | `update_plan` | plan store | current plan and version | atomic replacement, no pause |
| MCP resources | three resource tools | session MCP runtime | none beyond ordinary conversation logs | read-only network access |
| Process output | existing `shell_command` and `terminal` | process runtimes | full output artifacts where needed | bounded inline result |
| Context rollover | `new_context` | `ExecutionAgent` + wrapper | warning, tool result, and checkpoint messages | deferred epoch transition after result persistence |

## Shared Runtime Changes

### Shared Tool Registry

Agent creation must not connect an MCP server or call `tools/list`. The initial model context contains
builtin tools and `tool_discovery`; every callable MCP tool starts unloaded. Use one shared runtime
registry for both always-present handlers and MCP handlers loaded later:

```rust
pub struct ToolInvocationContext {
    // existing fields...
    pub tool_registry: Arc<parking_lot::Mutex<ToolRegistry>>,
}

pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn ToolHandler>>,
}
```

Use an owned `Arc`, not a lifetime-bound `&Mutex<ToolRegistry>`, so cloned invocation contexts and
asynchronous handler futures can share the registry without tying them to an `ExecutionAgent` borrow.
Change registry values from `Box<dyn ToolHandler>` to `Arc<dyn ToolHandler>` so dispatch can clone the
selected handler while holding the lock, release the guard, and only then await execution:

```rust
let tool = {
    let registry = ctx.tool_registry.lock();
    registry.get_cloned(tool_name)
}
.ok_or_else(|| anyhow::anyhow!("unknown tool: {tool_name}"))?;

tool.execute(args, ctx).await
```

No `parking_lot` guard may cross an `.await`. `tool_discovery.load` starts or reuses the selected MCP
server, performs live `tools/list`, refreshes durable catalog data, and constructs handlers before it
locks the registry. It then performs one short, synchronous batch registration. `unload` likewise
finishes runtime and catalog decisions before briefly locking the registry to remove handlers.

Add `ToolRegistry::register_batch(Vec<Arc<dyn ToolHandler>>)` and prevalidate the complete batch before
inserting anything. Duplicate names inside the batch fail. A registered name may be replaced only
when its existing and incoming origins are identical, which supports a live schema refresh; a name
owned by another origin makes the whole batch fail without mutation. `tool_discovery.unload` directly
inspects the registry and must verify that every removal is an MCP handler from the requested server.
Builtin/control-tool protection is therefore an `unload` action invariant, not a general registry
policy or a `ToolRegistryControl` wrapper.

Each model request records the exact tool-name snapshot sent with that request. Dispatch verifies an
inbound name against that snapshot before looking in the registry. A model cannot invoke a hidden
handler by guessing its name or load and invoke a tool in the same response. Registry mutations take
effect when the next model request is built.

The initial registry should include these builtin and control tools:

- essential base file and shell tools;
- `tool_discovery`;
- `request_user_input`;
- `update_plan`;
- threshold-gated `new_context` (registered at startup but hidden until armed);
- MCP resource tools.

All MCP callable tools are deferred regardless of catalog size. Builtins remain resident in the first
version. MCP load state belongs to the live `ExecutionAgent` and its session `McpSessionRuntime`,
persists until explicit `unload` or Agent destruction, and is not written to the database.

### Control Tool Runtime

`request_user_input`, `update_plan`, and `tool_discovery` need session-scoped
state that ordinary stateless handlers do not. Introduce one small runtime assembled by
`AgentFactory`:

```rust
pub struct AgentControlRuntime {
    pub session_id: String,
    pub discovery: ToolDiscovery,
    pub input_requests: AgentInputRequestStore,
    pub plans: AgentPlanStore,
}
```

`ToolDiscovery` owns `GlobalToolCatalogStore` and `McpSessionRuntime`; `ToolRegistry` remains a
runtime-only handler collection and must not own `DataHome`, a database pool, or catalog logic. Other
handlers receive only the specific cloneable service they need. Context rollover state belongs to
`ExecutionAgent`; it is not exposed through `ToolInvocationContext`. Apart from the shared registry
needed for discovery, do not add database pools, UI handles, or the complete control runtime to the
general `ToolInvocationContext`.

`request_user_input` additionally needs the current run cancellation token. Add a narrowly scoped
cancellation handle to `ToolInvocationContext`, or dispatch this tool through an explicit control-tool
branch in `ExecutionAgent`. The latter is preferred if adding cancellation to all handlers would make
the generic contract misleading.

### Barrier Control Calls

A waiting control call cannot be treated like an ordinary member of a parallel batch. Add an
execution classification:

```rust
pub enum ToolExecutionMode {
    Concurrent,
    Barrier,
}
```

`request_user_input` is a `Barrier`. The scheduler must finish preceding calls, execute it alone,
then continue only after it resolves. The complete `tool_discovery` tool is also a `Barrier` in the
first version. Its `search` and `list` actions are logically read-only, but serializing all four
actions avoids argument-dependent scheduling and guarantees a stable load-state snapshot.
`update_plan` may use normal ordered execution. `new_context` is also a `Barrier`: once it returns
a reset intent, later calls in the same model response are recorded as not executed so they cannot
produce side effects in the epoch being retired.

This classification is independent of `parallel_safe`: it describes an orchestration barrier, not
whether two handlers happen to be thread-safe.

## 1. Tool Discovery And MCP Activation

### Public Contract

`tool_discovery` has four actions:

| Action | Purpose | Connects MCP | Mutates model context |
| --- | --- | --- | --- |
| `search` | Search server metadata and cached tools | no | no |
| `list` | Page through available servers not loaded by this Agent | no | no |
| `load` | Start a server, refresh it, and expose selected schemas | yes | yes, next request |
| `unload` | Remove selected schemas and release the Agent's server reference | no | yes, next request |

There is no `kind` argument. Search always considers both server and tool metadata and groups results
by server.

Search request:

```json
{
  "action": "search",
  "query": "create an issue in github",
  "limit": 8
}
```

Compact grouped result:

```json
{
  "servers": [
    {
      "server_id": "github",
      "name": "GitHub",
      "description": "GitHub repository operations.",
      "loaded": false,
      "score": 14.1,
      "matched_tools": [
        {
          "name": "create_issue",
          "description": "Create an issue in a repository.",
          "loaded": false,
          "score": 12.4
        }
      ]
    }
  ]
}
```

`search` omits servers whose complete current tool set is already loaded. A partially loaded server
may still appear, but `matched_tools` contains only matching tools not currently exposed. This lets
the Agent incrementally load another tool without putting the already activated server back into the
general `list` results.

List request:

```json
{
  "action": "list",
  "page_size": 10,
  "next": null
}
```

List response:

```json
{
  "servers": [
    {
      "server_id": "github",
      "name": "GitHub",
      "description": "GitHub repository operations.",
      "tags": ["git", "issues", "pull-requests"],
      "tool_count": 24,
      "last_success_at": "2026-07-25T10:30:00Z"
    }
  ],
  "next": "opaque-cursor",
  "has_more": true,
  "loaded_server_ids": ["filesystem"]
}
```

`servers` contains enabled servers allowed by the current session policy and `AgentKind`, excluding
every server currently activated by this Agent. A server loaded with only selected tools, or loaded
with an explicit empty `tool_names` array for resources, is still considered loaded and excluded.
`loaded_server_ids` is a compact state summary rather than a second detailed listing.

`page_size` defaults to 10 and is clamped to `1..=20`. `next` is omitted or null for the first page;
the response returns null when no later page exists. Server rows are ordered by normalized name and
stable server id. Pagination must use a keyset cursor, never SQL offset.

The opaque cursor contains a version, global directory generation, and the final sort key:

```json
{
  "version": 1,
  "catalog_generation": 42,
  "last_name": "github",
  "last_server_id": "github"
}
```

The encoded value is an implementation detail and callers must not inspect it. Installation,
modification, deletion, or a changed live discovery increments the global directory generation. A
cursor from another generation returns `cursor_expired` and instructs the Agent to restart from the
first page. Agent-local load and unload operations do not increment the global generation; each page
query simply applies the latest loaded-server exclusion before the keyset predicate. If the Agent
unloads a server whose sort key precedes its current cursor, that server appears on the next traversal
from page one rather than being inserted behind the active cursor.

Load selected tools:

```json
{
  "action": "load",
  "server_id": "github",
  "tool_names": ["create_issue", "update_issue"]
}
```

Omitting `tool_names` loads every current tool from that server. An explicit empty array starts the
server without exposing callable tools, which is useful when the Agent only needs MCP resources.

Unload has symmetric arguments. Omitting `tool_names` unloads every tool from the server. Unload
removes schemas and releases the Agent's reference; an underlying shared process is stopped only when
unused and past its idle timeout.

`load` and `unload` results return the current loaded-server entry, exposed tool names, total schema
bytes, and estimated token cost. This gives the Agent the context accounting previously assigned to
`list` without changing list's catalog-browsing responsibility.

### Global Directory And Session History

Discovery metadata belongs in the global Dolores database, not each session database. Add a global
server catalog and a global tool catalog:

```sql
CREATE TABLE tool_directory_meta (
    singleton           INTEGER PRIMARY KEY CHECK (singleton = 1),
    catalog_generation  INTEGER NOT NULL
);

CREATE TABLE mcp_server_catalog (
    server_id           TEXT PRIMARY KEY NOT NULL,
    name                TEXT NOT NULL,
    description         TEXT NOT NULL,
    tags_json           TEXT NOT NULL,
    config_hash         TEXT NOT NULL,
    enabled             INTEGER NOT NULL,
    status              TEXT NOT NULL,
    catalog_generation  INTEGER NOT NULL,
    tool_count          INTEGER NOT NULL,
    capabilities_json   TEXT NOT NULL,
    last_attempt_at     TEXT,
    last_success_at     TEXT,
    last_error          TEXT
);

CREATE TABLE global_tool_catalog (
    origin_json         TEXT PRIMARY KEY NOT NULL,
    source_kind         TEXT NOT NULL,
    server_id           TEXT,
    remote_name         TEXT,
    registered_name     TEXT NOT NULL,
    toolset             TEXT NOT NULL,
    description         TEXT NOT NULL,
    input_schema_json   TEXT NOT NULL,
    annotations_json    TEXT NOT NULL,
    emoji               TEXT NOT NULL,
    icons_json          TEXT NOT NULL,
    definition_hash     TEXT NOT NULL,
    active              INTEGER NOT NULL,
    discovered_at       TEXT NOT NULL,
    updated_at          TEXT NOT NULL,
    last_success_at     TEXT
);
```

Add one FTS5 discovery index with typed server and tool rows. It indexes server name, description,
and tags plus remote tool name and description. Search results are filtered by enabled state, session
MCP policy, allowed `AgentKind`, and model capabilities before ranking. Stable secondary ordering
uses server id and remote tool name.

Although builtin definitions are present in `global_tool_catalog`, the first version of
`tool_discovery` returns only dynamically loadable MCP servers and tools. Builtins are already in the
model context and cannot be loaded or unloaded.

The existing session-scoped `tool_catalog` remains unchanged in purpose: it stores presentation
snapshots for tools actually exposed or called in that conversation so historical icons survive MCP
server removal. Global discovery rows must not replace historical session snapshots.

Agent creation continues to synchronize builtin presentation rows. `tool_discovery.load` incrementally
upserts the selected MCP presentation snapshots without marking unrelated rows inactive. `unload`
marks those dynamic rows inactive but retains them for historical origin/icon lookup. This requires an
incremental catalog API in addition to the existing full-registry `ToolCatalogData::sync` operation.

Builtin definitions are also stored in `global_tool_catalog` for one complete directory. Core startup
computes their descriptors locally and synchronizes them asynchronously; Agent creation never waits
for that write because builtin handlers still come directly from code.

Use a canonical descriptor hash rather than `ToolHandler::version` for update detection. Compute
BLAKE3 over origin, name, description, canonical input schema, annotations, emoji, icons, and the
Dolores build id for builtins. Hash equality skips row updates and catalog notifications. For MCP
tools, the hash is metadata-only and does not avoid `tools/list`; it only avoids unnecessary writes.

### MCP Registration Lifecycle

Adding or modifying an MCP server is a validated operation:

1. resolve the proposed manifest, registration, and credential in staging state;
2. connect at least once using the proposed configuration;
3. call `tools/list` with the configured timeout and size limits;
4. if validation fails, do not commit the new registration;
5. if validation succeeds, atomically persist the registration and replace that server's catalog
   generation;
6. delete old tool rows absent from the successful response.

Deleting a server synchronously deletes its global server and tool catalog rows, invalidates loaded
Agent bindings, and lets the runtime pool terminate the server process. Session presentation rows are
not deleted.

Core startup asynchronously refreshes builtin descriptors and makes one bounded-concurrency
`tools/list` attempt for every enabled MCP server. Startup never waits for this maintenance task and
failed servers are not retried during that service lifetime; their previous tool rows remain
searchable while the server status records the error. Successful registration still provides the
initial catalog. Every later `load` performs a live `tools/list` before exposure, transactionally
refreshes the catalog, and then creates handlers from the current response. A startup or `load`
result is committed only while the server configuration hash still matches the definition used for
discovery, so an older background result cannot overwrite a newly saved configuration. If refresh
fails, the old directory remains searchable, exposure stays unchanged, and `load` returns the
connection error.

If a cached tool was removed, `load` reports it in `missing_tools` and returns current candidates. A
new tool absent from the cache remains reachable by searching for its server and loading that server;
the live refresh discovers it before schemas are exposed. Connected servers that emit
`tools/list_changed` mark their catalog dirty and refresh before the next `load` or model request.

### Load Limits

Loading an entire large server can recreate the context-size problem at a smaller scope. Enforce a
maximum loaded server count, maximum loaded tool count, and maximum aggregate schema bytes. This also
keeps the `loaded_server_ids` summary bounded. When an all-tools load exceeds either schema limit,
return the current tool list and require explicit `tool_names`. Selected tools are deduplicated and
checked against model capabilities before insertion.

### Runtime Ownership And Mutation Flow

```text
ToolDiscovery
  +-- GlobalToolCatalogStore
  +-- McpSessionRuntime
  `-- execute(ctx.tool_registry)

ToolInvocationContext
  `-- Arc<parking_lot::Mutex<ToolRegistry>>

ToolRegistry
  `-- BTreeMap<String, Arc<dyn ToolHandler>>
```

The registry is deliberately exposed directly to this internal control tool. Its mutex provides
memory safety; action-specific policy remains in `tool_discovery`. `search` does not acquire the
registry. `list` gets its loaded-server exclusion snapshot from `McpSessionRuntime`, not by reverse
engineering registered handlers; this correctly includes partially loaded and resource-only servers.
`load` and `unload` may perform slow MCP or database work, but acquire the registry only for their final
synchronous change. The entire `tool_discovery` handler remains a `Barrier` in the first version, so
two discovery actions cannot race within one Agent.

Registered names must be deterministic from stable server id and remote name. Sanitization collisions
append a short origin hash, never iteration-dependent `_2` or `_3` suffixes.

## 2. Structured User Input

### Public Contract

The first version supports one to three short questions, each with two or three predefined choices.
The UI may also provide a free-form answer field without requiring the model to declare an `Other`
option.

```json
{
  "questions": [
    {
      "id": "migration_mode",
      "header": "Migration",
      "question": "How should existing records be migrated?",
      "options": [
        {
          "label": "In place",
          "description": "Update existing rows in one transaction."
        },
        {
          "label": "On access",
          "description": "Migrate each row when it is first loaded."
        }
      ]
    }
  ]
}
```

The tool result returns the selected label or free-form response keyed by question id. It must not
return until the request is answered, canceled by stop, or reaches its configured expiry.

### Durable Model

Add a session database table:

```sql
CREATE TABLE agent_input_request (
    id              TEXT PRIMARY KEY NOT NULL,
    session_id      TEXT NOT NULL,
    run_id          TEXT NOT NULL,
    tool_call_id    TEXT NOT NULL,
    questions_json  TEXT NOT NULL,
    answer_json     TEXT,
    status          TEXT NOT NULL,
    created_at      TEXT NOT NULL,
    answered_at     TEXT,
    expires_at      TEXT
);

CREATE INDEX idx_agent_input_request_session_status
    ON agent_input_request(session_id, status, created_at);
```

Valid states are `pending`, `answered`, `canceled`, `expired`, and `interrupted`. State transitions
must use a conditional update from `pending`, making duplicate UI submissions idempotent.

The request must be committed before emitting its notification. The database is the only source of
truth and the communication bridge between the tool and Sidecar; notifications are latency hints and
there is no in-memory waiter or reliable-delivery requirement. On startup, stale `pending` rows become
`interrupted`; Dolores does not pretend it can restore the exact suspended Rust future after a process
restart.

### Database Coordination And CoreService

`AgentInputRequestStore` is a narrow session-database API used by the handler. It creates a request,
reads one request by primary key, and performs conditional terminal-state transitions. It contains no
waiter, subscription, or process-local answer state. CoreService provides:

```rust
pub async fn list_pending_agent_input(session_id: &str) -> Result<Vec<AgentInputRequest>>;
pub async fn answer_agent_input(request_id: &str, answer: Value) -> Result<()>;
pub async fn cancel_agent_input(request_id: &str) -> Result<()>;
```

`answer_agent_input` validates the answer against the stored question schema and uses a conditional
update from `pending` to `answered`. `cancel_agent_input`, tool expiry, and Agent stop use the same
pattern for `canceled` or `expired`. Exactly one transition wins; a zero-row update reads the existing
terminal state rather than overwriting it. CoreService emits a notification only after the transaction
commits.

After creating and committing the request, `request_user_input` polls its row by primary key once per
second. Use `tokio::time::interval` with `MissedTickBehavior::Skip` and `tokio::select!` over the next
tick and the current run cancellation token. `answered` returns the validated stored answer;
`canceled`, `expired`, and `interrupted` return their corresponding normal tool result. When the local
deadline or stop signal wins, the handler conditionally writes the terminal state, re-reads the row if
another transition already won, and exits without leaving a `pending` request. Transient scheduling
delays must not cause accumulated catch-up queries.

Add `DataChangedEvent::AgentInputRequest { session_id, request_id }`. Sidecar responds by querying
CoreService and immediately rendering the pending request. While a conversation is active, Sidecar
also queries that session's pending requests once per second, so a dropped notification, delayed UI
subscription, or page reload cannot hide a request. It must not scan every session. Notification
payloads are not the source of truth.

### UI Behavior

- Show the request inline after the corresponding tool call and in the composer area.
- Disable ordinary message submission while an exclusive answer is required, but keep Stop active.
- Use radio choices for one answer, checkboxes only if a future schema explicitly allows multiple
  answers, and a text input for free-form responses.
- Preserve answered requests in conversation history but collapse their controls.
- Never infer an answer when the window closes; the request remains pending until expiry or stop.
- Stop polling when the conversation is no longer active and restart with an immediate query when it
  becomes active again.

## 3. Durable Agent Plan

### Public Contract

```json
{
  "explanation": "Schema inspection is complete; implementation starts next.",
  "plan": [
    {"step": "Inspect current schema", "status": "completed"},
    {"step": "Implement migration", "status": "in_progress"},
    {"step": "Run migration tests", "status": "pending"}
  ]
}
```

Allowed statuses are `pending`, `in_progress`, and `completed`. At most one item may be
`in_progress`. An empty plan clears the current plan. Limit plans to 50 items and normalize
whitespace without silently truncating step text.

### Durable Model

One current snapshot per session is sufficient for the first version:

```sql
CREATE TABLE agent_plan (
    session_id       TEXT PRIMARY KEY NOT NULL,
    version          INTEGER NOT NULL,
    explanation      TEXT,
    items_json       TEXT NOT NULL,
    updated_at       TEXT NOT NULL
);
```

`update_plan` performs validation and atomic replacement, increments `version`, and returns the new
snapshot. The ordinary assistant tool call and result remain in conversation history, while the table
provides the efficient current-state read model.

CoreService exposes `get_agent_plan(session_id)` and emits
`DataChangedEvent::AgentPlan { session_id, version }` only after commit. The Sidecar renders the plan
as an unframed compact section rather than parsing assistant prose.

The first version does not add optimistic locking because one `ExecutionAgent` serializes a
session's model turns. A future external plan editor can add `expected_version` if concurrent writes
become real.

## 4. MCP Resources

### Session MCP Runtime

The current manager eagerly connects servers and gives each `McpTool` an `Arc<McpClient>`. Replace
that with an initially empty, session-scoped runtime used by both `tool_discovery` and resource
handlers:

```rust
pub struct McpSessionRuntime {
    clients: BTreeMap<String, Arc<McpClient>>,
}
```

`ToolSet` creates this runtime without connecting anything. `tool_discovery.load` inserts the live
client after successful connection and refresh. Resource handlers are builtin and always available,
but operate only on servers loaded into this runtime. An explicit empty `tool_names` array can load a
server for resources without exposing callable schemas.

### Public Contracts

`list_mcp_resources`:

```json
{"server": "postgres", "cursor": null}
```

`list_mcp_resource_templates` uses the same optional server and cursor fields.

`read_mcp_resource` requires an exact stable server id and a URI:

```json
{"server": "postgres", "uri": "schema://public/users"}
```

List results include the stable server id with every item. When no server is specified, Dolores
queries loaded, capable servers concurrently with a bounded limit and returns partial per-server
errors instead of failing the complete aggregation. It never starts every installed server
implicitly.

An aggregate cursor is an opaque, versioned base64url JSON envelope containing per-server cursors.
Clients must never inspect it. Invalid or stale cursors produce `InvalidArgs`, not a server call.

### Resource Content

- Text content is returned inline up to a configured byte limit.
- Oversized text and binary blobs are written under the session private directory and returned as
  typed artifact references with MIME type, byte count, and path.
- Image resources may use the existing synthetic image attachment path when the active model supports
  image input.
- Resource URIs and server ids are preserved exactly; do not sanitize them into callable tool names.
- `read_mcp_resource` is `SideEffect::Read`, but still represents network access and should use MCP
  client timeouts and response-size limits.

Tool discovery indexes server and callable-tool metadata. MCP resource instances and template
contents are not part of that index; resource listing remains explicit after the server is loaded.

## 5. Structured And Bounded Process Output

This track changes existing tools; it does not add a new tool name.

### Shared Result Shape

Define reusable process-output DTOs:

```rust
pub struct ProcessOutput {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub wall_time_ms: u64,
    pub stdout: OutputExcerpt,
    pub stderr: OutputExcerpt,
}

pub struct OutputExcerpt {
    pub content: String,
    pub total_bytes: u64,
    pub start_offset: u64,
    pub end_offset: u64,
    pub truncated: bool,
    pub path: Option<String>,
}
```

`shell_command` adds `command` and `cwd` to this shape. Terminal `tail`, `wait`, and `send` retain
their action and pid fields but use the same excerpt field names and offset semantics.

### Shell Execution

Replace `wait_with_output`, which buffers complete stdout and stderr, with concurrent streaming
readers:

1. create a per-call output directory under `PrivateDir`;
2. stream stdout and stderr to separate files;
3. maintain fixed-size inline excerpt buffers while streaming;
4. wait for process completion or timeout;
5. on timeout, terminate the process tree and await reaping;
6. return excerpts and artifact paths.

This prevents an unbounded child process from exhausting core memory. Both streams must be drained
concurrently to avoid pipe deadlocks. On Windows, process-tree termination should use the existing
process-management facilities where possible rather than leaving grandchildren running.

Suggested defaults:

```text
inline stdout:  8 KiB
inline stderr:  4 KiB
maximum caller-requested inline output: 64 KiB
full artifact retention: session lifetime
```

Use a head-and-tail excerpt for truncated output so the model sees both startup failures and final
test summaries. Clearly report omitted byte ranges. Do not truncate a UTF-8 scalar in the inline
string; offsets remain byte offsets into the artifact.

### Compatibility

The result should standardize on `exit_code`, not the current `returncode`. Because tool results are
an agent protocol rather than a public persistence schema, this can be a documented breaking change.
Conversation history remains readable because old results are stored as ordinary JSON text.

## 6. Proactive Context Rollover

`ExecutionAgent` keeps only the lightweight state needed to decide when rollover becomes available:
the latest provider-reported input usage, a conservative estimate for messages appended afterward,
and whether the warning has already been injected in the current epoch. The trigger is:

```text
estimated_input_tokens / (max_context_tokens - max_completion_tokens) >= 0.90
```

At most once per epoch, crossing the threshold appends a synthetic user warning and exposes the
otherwise hidden `new_context` schema on the next model request. The warning asks the model to call
the tool alone with a self-contained continuation summary. Recovery agents do not register this
tool, so they cannot recursively enter proactive rollover.

`new_context` validates a non-empty bounded `summary` and returns
`ToolOutput::NewContext`; it does not mutate history itself. `ExecutionAgent` first persists
the assistant tool call, every tool result, and message metadata, then returns an internal reset
outcome. `AutonomousAgent` applies that outcome by creating the next epoch and storing the summary as
a synthetic user checkpoint with explicit model-generated provenance. Execution then resumes with
no duplicate pending input because the checkpoint is already the new epoch prompt.

Provider context-limit errors still enter Recovery. Recovery-generated summaries use the same epoch
transition method, keeping one durable and testable reset path while retaining Recovery as the
fallback.

## CoreService And Notification Surface

Add only APIs needed by UI or external clients:

```rust
// Global tool directory and session-filtered discovery diagnostics
pub async fn search_tool_directory(session_id: &str, query: &str, limit: usize)
    -> Result<Vec<ToolDiscoveryServerMatch>>;

// Human input
pub async fn list_pending_agent_input(session_id: &str)
    -> Result<Vec<AgentInputRequest>>;
pub async fn answer_agent_input(request_id: &str, answer: Value) -> Result<()>;
pub async fn cancel_agent_input(request_id: &str) -> Result<()>;

// Current plan
pub async fn get_agent_plan(session_id: &str) -> Result<Option<AgentPlanData>>;
```

MCP resource calls and context rollover are model-only behavior, not general UI queries in the first
version. Process artifacts use existing conversation/tool results and private artifact paths.

Extend `DataChangedEvent` with:

```rust
AgentInputRequest { session_id: String, request_id: String },
AgentPlan { session_id: String, version: u64 },
ToolDirectory { server_id: String, generation: u64 },
```

As with current conversation notifications, emit only after the related transaction commits.

## Implementation Order

### Phase 1: Shared Contracts And Context Rollover

- Add `ToolExecutionMode` and barrier scheduling behavior.
- Change `ToolRegistry` handlers to `Arc<dyn ToolHandler>` and share the registry through
  `ToolInvocationContext` behind `parking_lot::Mutex`.
- Clone a handler under the registry lock and release the guard before awaiting execution.
- Record and enforce the exact tool-name snapshot sent with each model request.
- Add threshold-gated `new_context` with a deferred reset output and shared epoch transition path.
- Test cancellation, ordering, capability filtering, threshold boundaries, one warning per epoch,
  dynamic tool visibility, and checkpoint restoration.

This phase creates the smallest runtime primitives and validates that session-scoped control state can
be shared safely.

### Phase 2: Tool Catalog And Discovery

- Add the global server/tool catalog schemas and unified FTS5 ranking.
- Synchronize builtin descriptors asynchronously with canonical definition hashes.
- Make MCP add/update validate with a successful connection and `tools/list` before commit.
- Make MCP deletion remove global discovery rows and invalidate live bindings.
- Build `ToolDiscovery`, owning `GlobalToolCatalogStore` and `McpSessionRuntime`, plus the `search`,
  `list`, `load`, and `unload` actions.
- Add atomic registry batch registration and action-local validated MCP removal.
- Add bounded keyset pagination for unloaded server listing and global-generation cursor invalidation.
- Remove eager MCP discovery from every Agent creation path.
- Add session MCP runtime reference counting and idle shutdown.
- Verify that loaded schemas appear on the next request and unloaded schemas are no longer callable.

MCP exposure persists for the live Agent until explicit unload or Agent destruction. It is not
durable session state. Conversation presentation snapshots remain durable and independent.

### Phase 3: Bounded Process Output

- Introduce shared process-output DTOs.
- Stream `shell_command` output to artifacts with bounded previews.
- Kill and reap timed-out process trees.
- Align terminal excerpt naming and offset semantics.
- Add large-output, invalid UTF-8, timeout, and concurrent stdout/stderr tests.

### Phase 4: MCP Resources

- Reuse servers activated through the session `McpSessionRuntime`.
- Add capability-aware resource handlers.
- Implement opaque aggregate cursors and bounded concurrent listing.
- Route text, binary, and image content through existing result/attachment paths.
- Add mock-server protocol and partial-failure tests.

### Phase 5: Durable Plans

- Add the `agent_plan` schema, CRUD, validation, and `update_plan` handler.
- Add CoreService query and post-commit notification.
- Render current plan in Sidecar.
- Test atomic replacement, version increments, validation, and restart reads.

### Phase 6: User Input Pause And Resume

- Add request persistence and the narrow `AgentInputRequestStore`; do not add an in-memory broker.
- Add exclusive `request_user_input` execution with one-second database polling, stop, and expiry
  handling.
- Add conditional CoreService answer/cancel commands and post-commit notifications.
- Add Sidecar question controls, immediate notification handling, and active-session polling.
- Test duplicate answers, answer/stop races, expiry, restart interruption, dropped notifications, and
  polling behavior.

This is last because it crosses the most lifecycle boundaries and must not be approximated as a
handler that waits on UI state without durable coordination.

## Testing Strategy

### Unit Tests

- Global catalog migration, generation replacement, and FTS synchronization.
- BM25 result ordering, filtering, limits, and fallback ranking.
- List page-size clamping, stable keyset ordering, cursor decoding, and generation rejection.
- List exclusion for fully, partially, and resource-only loaded servers.
- Shared registry load/unload, collision rollback, and next-request semantics.
- Canonical definition hashing and deterministic registered-name collisions.
- MCP registration rollback when validation or `tools/list` fails.
- Plan schema validation and state transitions.
- Input request/answer validation, conditional terminal transitions, and polling interval behavior.
- Cursor encoding, decoding, version rejection, and per-server pagination.
- Process excerpt offsets, UTF-8 boundaries, truncation, and timeout cleanup.
- Context-budget saturation and unknown-limit behavior.

### Integration Tests

- Agent creation performs no MCP connection or `tools/list` call.
- `tool_discovery.search` performs no connection and returns grouped server/tool matches.
- `tool_discovery.list` returns multiple pages without duplicates and excludes loaded servers.
- Installing or changing a server invalidates an older list cursor with `cursor_expired`.
- Loading a server between pages filters it without invalidating the global cursor.
- `tool_discovery.load` refreshes the server and exposes selected tools on the next turn.
- `tool_discovery.unload` removes schemas without deleting global or session history rows.
- Loading a stale removed tool returns `missing_tools` after refreshing the global catalog.
- Loading a server discovers a new tool that was absent from the cached catalog.
- A plan update is queryable before its notification reaches Sidecar.
- A user-input request survives UI reload and a dropped notification, accepts one answer, and resumes
  the waiting run within the polling interval.
- Simultaneous stop and answer produce exactly one terminal state without leaving a pending row.
- Resource listing aggregates multiple servers and preserves partial errors.
- Multi-megabyte shell output keeps core memory bounded and remains readable from its artifact.

### UI Tests

- Pending and answered input-request states.
- Notification-driven immediate display plus active-session polling fallback.
- Plan refetch after notification and after full application reload.
- No duplicate answer submission during delayed CoreService responses.
- Tool icons continue to resolve from origin after deferred discovery.

## Acceptance Criteria

- Agent startup and initial model context are independent of installed MCP tool count.
- No MCP callable schema is exposed before an explicit `tool_discovery.load`.
- Search and list never connect servers; load is the only discovery action that connects.
- List is bounded to 20 servers per page, uses a stable opaque cursor, and excludes loaded servers.
- Load always refreshes the selected server before changing the shared runtime registry.
- Unloaded tools cannot be invoked by guessing their registered names.
- MCP add/update cannot commit without one successful discovery; deletion removes global rows.
- User-input requests are durable before display, use no in-memory answer broker, and resolve exactly
  once through database state transitions.
- Plans remain available after restart without parsing conversation prose.
- MCP resource tools honor server capabilities, cursors, timeouts, and response limits.
- `shell_command` memory usage is bounded independently of child output size.
- Terminal and shell results report consistent offsets and truncation metadata.
- Context remaining is explicit about unknown or estimated values.
- All new UI reads go through CoreService, and notifications remain refetch hints.

## Recommended First Milestone

The first mergeable milestone should include Phase 1 and Phase 2 only: proactive context rollover, the
shared runtime registry, the global tool directory, validated MCP registration, and `tool_discovery`. It
removes MCP latency from Agent creation and produces immediate prompt-size savings without requiring
Sidecar work. Process output and MCP resources can then proceed independently, while plan and
user-input features are implemented after their CoreService/UI contracts are agreed.
