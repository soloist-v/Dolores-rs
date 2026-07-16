# Core/UI Data Notification Refactor Plan

## Goal

Refactor Dolores into a clean core/UI split based on two rules:

- Core owns all durable and live application state.
- UI renders only from Core Service query APIs and uses notifications only as refetch hints.

The UI must not depend on command-return snapshots, direct database access, local runtime guesses, or polling as the primary freshness mechanism. After any user action or background agent event, the UI should be able to recover the correct state by querying Core Service.

## Current State

The current implementation is partially aligned with this model, but not clean enough.

What already exists:

- `RuntimeNotification` provides an internal broadcast channel for lifecycle and data-change events.
- `RunLog` uses an actor-style writer loop to serialize run log writes.
- Sidecar commands read session lists and timelines from `DataHome`/`RunLog`.
- Active runtime timeline reads call `flush()` before loading data, which reduces writer queue races.

What is still wrong:

- Sidecar does not subscribe to runtime notifications as its primary update path.
- Sidecar relies on command-return snapshots and polling to refresh sessions/timelines.
- Sidecar commands directly assemble UI data from storage/runtime pieces instead of going through a single Core Service query boundary.
- Some notifications are emitted by `AgentRunLogger` when a write is enqueued, not after the write is durable and queryable.
- `DataHome` writes are not consistently paired with data-change notifications.
- `RuntimeHandle` mixes agent interaction, session/timeline queries, lifecycle control, and notification subscription.
- Sidecar keeps only one active runtime instead of managing session-bound agents as service state.
- Different write paths decide their own notification behavior, so correctness is scattered.

This creates races where the UI can briefly read stale state, then stop polling because stale state says the session is completed.

## Target Principles

### Core Service Is The UI Boundary

UI must never talk directly to storage or runtime internals. It should only use a Core Service API:

```text
UI -> CoreService query/command/subscribe APIs
```

Core Service is responsible for combining:

- durable state from `DataHome`, `RunLog`, and session databases
- live state from `AgentManager`, `AgentHandle`s, process managers, and tool runtimes
- derived read models such as session summaries, timeline pages, usage summaries, and running status

This makes Core Service the only UI-facing source of truth, while storage remains an implementation detail inside core.

### Durable State Is Persisted

Everything that must survive restart should be persisted:

- session creation/title/rename/delete
- final session status such as completed, interrupted, error, or ready
- selected model
- workspace path
- user messages
- assistant messages
- reasoning/thinking blocks
- tool start/result/metadata
- stream chunks
- usage metadata
- durable errors
- reset/delete operations

Runtime-only state does not have to be forced into the database. For example:

- bound agent is currently running
- run is stopping
- agent is booting/restoring
- process is still attached
- stream is currently active

These live facts should be owned by agent/server state and exposed through Core Service query results.

### Queries Compose Durable And Live State

UI-facing query APIs should return composed state.

For example, `list_sessions()` should not simply return the last persisted session status. It should combine:

- persisted session metadata from storage
- active agent overlay from `AgentManager`

If storage says a session was previously `completed` but its bound agent currently has an active run, the query should return `running`.

The database should preserve durable history; Core Service should present current truth.

### Sessions Are Durable, Agents Are Live

The target model should not expose `Runtime` as a primary concept.

Instead:

- `Session` is a durable database object.
- `Agent` is a live actor that can be bound to a session.
- `AgentManager` owns live agents and returns `AgentHandle`s.
- `AgentHandle` only exposes agent-local interaction and live state.
- `CoreService` owns the relationship between sessions, agents, storage, and notifications.

This keeps each component narrow:

- storage persists session and timeline state
- agent actors execute work
- agent handles talk to one agent
- agent manager tracks live agents
- core service exposes application-level APIs

`Runtime` may remain temporarily during migration, but it should become an internal compatibility layer or disappear into smaller types such as `AgentEnvironment`.

### Notifications Are Refetch Hints

Notifications should never carry enough data for the UI to become a second source of truth.

A notification should say:

- which data changed
- where it changed
- enough ordering information to dedupe/coalesce events

The UI then decides which Core Service query to reload.

## Target Architecture

```text
UI
  |
  | query / command / subscribe
  v
Core Service
  |
  +----------------------+----------------------+
  |                      |                      |
  v                      v                      v
Durable Store       AgentManager          Notification Hub
DataHome / RunLog   AgentHandle map       service events
  |                      |                      |
  v                      v                      v
session rows        session-bound agents  Tauri event bridge
timeline rows             |                      |
                          v                      v
                  AgentEnvironment        UI refetches
                  tools/processes         Core Service queries
```

The only allowed direction for UI data is:

```text
Core Service query -> UI state
```

The only allowed role for notifications is:

```text
core-visible state changed -> notification -> UI refetches through Core Service
```

## Notification Model

Introduce a stable serializable event for UI-facing notifications:

```rust
pub struct DataChangedEvent {
    pub session_id: Option<String>,
    pub entity_kind: DataEntityKind,
    pub entity_id: Option<String>,
    pub seq: Option<i64>,
    pub reason: Option<String>,
}

pub enum DataEntityKind {
    SessionList,
    Session,
    Timeline,
    ChatItem,
    StreamChunk,
    ToolCall,
    Model,
    Settings,
}
```

Guidelines:

- `session_id` is present for session-scoped changes.
- `entity_kind` tells the UI what query to refresh.
- `entity_id` is optional and only used for targeted refreshes.
- `seq` is monotonic when the changed table has a natural sequence.
- `reason` is diagnostic only and must not drive UI logic.

Initial coarse events are acceptable. It is better to start with reliable coarse invalidation than premature fine-grained patching.

## Persistence Boundaries

### RunLog

`RunLog` should own notifications for run-log-backed durable data.

Move notification emission into the writer loop after successful writes:

- `StartSession` -> `Session`, `SessionList`
- `EndSession` -> `Session`, `SessionList`
- `Event(user_message)` -> `Timeline`, `Session`
- `Event(model_response)` -> `Timeline`
- `Event(tool_start)` -> `Timeline`, `ToolCall`
- `Event(tool_result)` -> `Timeline`, `ToolCall`
- `StreamChunk` -> `StreamChunk`, optionally `Timeline`
- `UpdateToolCallMetadata` -> `ToolCall`, optionally `Timeline`
- `ResetFromUserChatItem` -> `Timeline`, `Session`

`AgentRunLogger` should only enqueue log operations. It should not notify UI-visible data changes directly.

### DataHome

`DataHome` should own notifications for durable app/session/config metadata:

- create/prepare session
- update session status
- update session preview/title
- set session model
- rename/delete session
- model provider/model CRUD
- MCP config CRUD
- desktop/sidecar settings writes

There are two clean implementation options:

- Add an optional `DataChangeNotifier` to `DataHome`.
- Put all `DataHome` mutations behind a small actor that writes first, then notifies.

The actor approach is cleaner long-term, but an injected notifier is a smaller migration step.

### AgentManager

Agent-owned live state should also produce notifications, even when no database write is required:

- agent started/stopped
- run started/stopping/finished
- active agent binding changed
- process/tool state changed

These notifications mean that Core Service query results may have changed. They do not imply that a durable database row changed.

### AgentHandle

`AgentHandle` should be narrow. It should only expose direct operations and live information for one agent:

- send input
- interrupt/stop current run
- report live run status
- report current agent id/session binding
- optionally expose agent-local diagnostics

It should not expose:

- session list queries
- timeline loading
- settings/model CRUD
- storage handles
- global notification subscription
- application-level lifecycle management

Those belong to `CoreService`.

### AgentEnvironment

Agent execution still needs environment objects, but they should be internal configuration rather than a UI-facing runtime abstraction:

- workspace
- private dir
- session store
- run logger
- tool registry builder
- process/tool runtimes
- model/profile/config

This can replace the current broad `AgentRuntime` packaging with a smaller internal object used when creating or restoring a session-bound agent.

## Agent Notifications

Keep agent lifecycle notifications separate from durable data notifications:

- `Started`
- `Stopped`
- `RunStarted`
- `RunFinished`
- `Error`

These are useful for agent control and diagnostics, but the UI should still refetch Core Service state after receiving them.

The existing `RuntimeNotification` can be migrated into a more general service/agent notification model.
`DataChanged` should become a wrapper around the stable `DataChangedEvent`.

For UI purposes, lifecycle notifications should either:

- be converted into `DataChangedEvent` by Core Service, or
- be forwarded as separate service events that still cause a query refresh

The frontend should not manually patch session status from lifecycle events.

## Sidecar Event Bridge

Sidecar should subscribe to core notifications and forward only serializable UI events through Tauri:

```text
CoreService::subscribe()
    -> sidecar backend task
    -> app.emit("sidecar://data-changed", event)
    -> React listener
    -> refetch affected Core Service queries
```

The bridge should:

- start with Core Service
- stop with Core Service
- tolerate receiver lag by emitting a coarse refresh event
- never mutate UI state directly
- never send full chat messages or session lists
- subscribe to Core Service, not individual agent handles

The frontend should listen once at app startup and route events through a small invalidation layer.

## Frontend Refetch Rules

React state should be updated only by query results.

Suggested initial behavior:

- `SessionList` -> reload `list_sessions`
- `Session` -> reload `list_sessions`; if active session matches, reload current session summary
- `Timeline` -> if active session matches, reload timeline or incremental timeline
- `StreamChunk` -> if active session matches, reload stream chunks or reload timeline
- `ToolCall` -> if expanded tool matches, reload tool detail; otherwise reload timeline
- `Settings`/`Model` -> reload settings/model caches

Polling should remain only as a fallback:

- app regains focus
- notification receiver lagged
- service event bridge unavailable
- debug/dev mode safety net

## Command Responses

Commands that mutate data should return operation results, not UI snapshots.

For example, `send_user_input` should eventually return:

```rust
pub struct SendUserInputResponse {
    pub session_id: String,
    pub run_id: String,
}
```

The frontend should then rely on `DataChanged` notifications to refetch session and timeline data through Core Service queries.

During migration, commands may keep returning snapshots for compatibility, but UI logic should stop depending on those snapshots as soon as notification-driven refetch is available.

## Ordering And Coalescing

Notifications may be frequent during streaming. The UI should coalesce them:

- debounce timeline refetches within a short window, such as 50-150 ms
- always immediately refetch lifecycle/status changes
- merge repeated events for the same `session_id/entity_kind`
- use `seq` to ignore stale events when available

Do not try to push every token delta directly into React state. Let Core Service remain the read model boundary.

## Migration Plan

### Phase 1: Define Contracts

- Add `CoreService` as the UI-facing boundary for sidecar/desktop commands.
- Add serializable `DataChangedEvent` and `DataEntityKind`.
- Define query APIs such as `list_sessions`, `get_session`, `load_timeline`, `load_tool_call`, and `load_settings`.
- Define command APIs such as `send_input`, `interrupt`, `rename_session`, `delete_session`, and `set_model`.
- Define `AgentHandle` as the narrow per-agent interaction interface.
- Define `AgentEnvironment` as the internal object used to create a session-bound agent.
- Add tests for event serialization.

### Phase 2: Introduce CoreService Over Existing Runtime

- Let `CoreService` compose durable storage with live agent overlays.
- Make session status query logic live-state-aware.
- Keep current command response shapes temporarily for frontend compatibility.

This phase may still delegate to the existing `AgentRuntime` internally. The goal is to create the service boundary first.

### Phase 3: Move Sidecar Commands Behind CoreService

- Route all sidecar commands through `CoreService`.
- Remove direct UI command access to `DataHome`, `RunLog`, and `RuntimeHandle`.
- Replace direct `DataHome`/`RunLog` usage in sidecar commands with `CoreService` calls.
- Keep current command response shapes temporarily for frontend compatibility.

### Phase 4: Sidecar Event Bridge

- Add a sidecar backend subscription task for `CoreService`.
- Emit `sidecar://data-changed` Tauri events.
- Add a React listener and query invalidation layer.
- Keep current polling as fallback.

### Phase 5: Split RuntimeHandle Responsibilities

- Move session/timeline/settings queries out of `RuntimeHandle` into `CoreService`.
- Move global notification subscription out of `RuntimeHandle` into `CoreService`.
- Keep only agent-local interaction on `AgentHandle`.
- Replace single active sidecar runtime state with service-managed session-agent bindings.

### Phase 6: Move RunLog Notifications To Writer Boundary

- Add `DataChangeNotifier` to `RunLog`.
- Emit notifications from the writer loop only after successful writes.
- Remove `AgentRunLogger` data-change notification responsibility.
- Keep `AgentEvent` only if it is still useful for diagnostics.

### Phase 7: Normalize DataHome Notifications

- Add a notifier or write actor to `DataHome`.
- Emit after session/model/settings mutations.
- Remove ad hoc runtime-side `notify_data_changed` calls for data already covered by `DataHome`.

### Phase 8: Normalize Agent Live-State Notifications

- Emit service-visible notifications when live agent state changes.
- Ensure `list_sessions` and session detail queries compose active agent state over durable state.
- Remove UI assumptions that persisted status alone determines running/completed display.

### Phase 9: Retire Public Runtime Concept

- Convert `AgentRuntime` into an internal compatibility layer or remove it.
- Move reusable setup code into `AgentEnvironment` creation.
- Let `AgentManager` own session-bound agent actors directly.
- Ensure Core Service remains the only application-level server API.

### Phase 10: Simplify Sidecar Commands

- Stop using mutation command snapshots as the primary UI update path.
- Change `send_user_input` and similar commands to return ids/status only.
- Make frontend transitions optimistic only for navigation, not data truth.

### Phase 11: Remove Primary Polling

- Remove interval polling from normal running sessions.
- Keep explicit refresh and focus/lag fallback refresh.
- Add logging for missed/lagged notifications.

## Testing Strategy

Core tests:

- write through `RunLog`, assert notification is emitted after data is queryable
- write through `DataHome`, assert notification is emitted after data is queryable
- query through `CoreService`, assert live agent state overlays durable session status
- streaming chunks emit coalescible notifications
- reset/delete operations emit coarse refresh events

Sidecar backend tests:

- service subscription forwards events
- replacing/stopping a bound agent does not leak stale notifications
- lagged receiver emits coarse refresh

Frontend tests:

- `DataChanged(SessionList)` refreshes sessions
- `DataChanged(Timeline)` refreshes active session timeline
- events for inactive sessions do not disrupt current chat scroll state
- command-return snapshots are not required for visible updates

Manual validation:

- send first message from home, UI enters chat and displays user message
- follow-up message appears without manual refresh
- session list status changes to running/completed without manual refresh
- streaming thinking/tool/assistant blocks update without polling dependency
- restart app and durable state is reconstructed from storage
- live agent state disappears or is recovered according to service policy, without corrupting durable state

## Acceptance Criteria

The refactor is complete when:

- UI reads all app state through Core Service query APIs.
- Durable UI-visible data is persisted before durable data-change notifications are emitted.
- Live agent state changes produce service-visible notifications.
- Sidecar updates from notification-triggered Core Service reads.
- No generic UI code depends on direct database access or local runtime guesses to decide freshness.
- Polling is a fallback, not the main update mechanism.
- Mutation commands do not need to return full UI snapshots.
- A missed notification can be recovered by a coarse Core Service reload.

## Non-Goals

- No direct websocket-like streaming of full assistant tokens to the UI.
- No frontend-owned chat timeline patch protocol.
- No duplicate UI-side cache as a source of truth.
- No direct UI reads from `DataHome`, `RunLog`, or runtime internals.
- No special-case refresh logic for individual tools or agents unless represented as Core Service state changes.
