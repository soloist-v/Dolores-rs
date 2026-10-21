# Sidecar Timeline Window Refactor Plan

## Goal

Make Sidecar conversation history a cursor-driven, bidirectionally maintainable timeline window
that can load every persisted message without losing scroll position or discarding already loaded
history when live updates arrive.

The user-visible result must satisfy all of the following:

- a session opens at its newest persisted content;
- scrolling upward repeatedly loads every older page, not only one page;
- prepending a page preserves the item currently under the user's viewport;
- live agent updates never replace or remove already loaded history;
- switching sessions cannot apply a late response from the previous session;
- the UI explicitly distinguishes loading, retryable failure, and the real beginning of a
  conversation;
- database rows that do not project to visible items, or project to several visible items, do not
  affect pagination correctness.

## Confirmed Failure

The reported session contains 286 persisted conversation rows. Its first row is the original user
input, `分析一下激活原理`.

The first visible item at the top of the screenshot corresponds to persisted row 88. That boundary
matches the current implementation exactly:

1. `load_session_timeline` loads rows 187 through 286, the newest 100 rows.
2. The first `startReached` callback loads rows 87 through 186.
3. Row 87 is a synthetic tool-result row and is not independently rendered, so row 88 is the first
   visible item.
4. Rows 1 through 86 remain unloaded even though the viewport is at the apparent top.

The data is not truncated in SQLite. The renderer has loaded two pages and cannot request the third
page.

## Current Problems

### Render Index Is Not Managed For Prepending

`ChatView` passes a new `data` array to Virtuoso but does not provide `firstItemIndex`. Virtuoso's
`startReached` stream deduplicates the first rendered index. Because the first index remains `0`
after every prepend, the callback is not emitted for the next page.

The same omission means prepend behavior does not have an explicit scroll-anchor contract. A page
may appear above the viewport without preserving the item that caused the load, or the viewport may
jump to the new first item depending on measurement timing.

### The Renderer Derives A Database Cursor From A Rendered Item

`handleStartReached` uses `timeline[0].id` as the next database cursor. That couples database paging
to the current UI projection.

The projection is not one-to-one:

- one assistant conversation row can become several `ChatItem` rows;
- a synthetic tool-result row may produce no independent visible row;
- transient stream, recovery, and failure rows have no persisted conversation identity.

The backend already computes a cursor from raw conversation rows, but `SidecarTimelinePage` drops it
and exposes only `hasMore`. The renderer must not reconstruct that discarded cursor.

### Live Refresh Replaces The Loaded Window

`refreshChatSession` always requests the newest 100 conversation rows and calls
`setTimeline(timelineRows)`. If a user has loaded older pages, any timeline notification or the
running-session fallback poll can shrink the visible window back to the newest page.

Initial load, historical prepend, live reconciliation, truncation, and session reset currently
write to the same loose collection of React state variables. Their different semantics are not
encoded in one state transition boundary.

### Async Responses Are Not Owned By A Timeline Generation

A request can complete after the active session changes or after an operation such as truncation
establishes a new authoritative timeline. Session checks spread across refs and callers are not a
substitute for rejecting stale responses at the timeline state boundary.

### Page Boundaries Can Split Projection Context

Conversation paging operates on persisted rows while rendering operates on expanded chat items.
This is valid only if the page cursor remains a persisted-row cursor and projections can tolerate a
boundary between an assistant tool call and its following synthetic tool-result row. Cursor
progress must not depend on whether either row renders visibly.

## Design Principles

1. SQLite conversation order is authoritative for persisted history.
2. Backend cursors describe persisted rows and are opaque to the renderer.
3. The frontend owns a loaded timeline window, not an arbitrary replacement array.
4. Initial load, prepend, live upsert, and reset are distinct state transitions.
5. Persisted items and transient stream/progress items remain separate data layers.
6. Virtuoso receives the index information required to preserve prepend anchors.
7. Every async response is scoped to a session generation.
8. Notifications are invalidation or delta hints; they do not redefine the loaded range.

## Backend Contract

### Expose The Older Cursor

Replace the renderer-facing page shape with a cursor-bearing response:

```rust
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidecarTimelinePage {
    pub items: Vec<SidecarChatItem>,
    pub older_cursor: Option<String>,
}
```

`older_cursor` is the cursor to pass to the next older-page request. It is `None` only when the
query has reached the oldest persisted row. Use a string so the browser never needs to represent a
SQLite `i64` cursor as a JavaScript number.

The existing core query already returns `pagination.next_cursor`. Sidecar should forward it instead
of reducing the result to `has_more`.

### Unify Latest And Older Page Semantics

Use one command contract, even if the implementation keeps separate core query methods:

```rust
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadTimelinePageRequest {
    pub session_id: String,
    pub before: Option<String>,
    pub limit: Option<usize>,
}
```

- `before == None` means load the newest page.
- `before == Some(cursor)` means load the page immediately older than that cursor.
- the backend validates and parses the opaque cursor;
- the response always supplies the next `older_cursor`.

The default and maximum limits remain backend-owned. The first implementation may retain 100 as
the Sidecar page size.

Keeping separate `load_session_timeline` and `load_session_timeline_before` commands is acceptable
if they return the identical response contract. The important invariant is that the cursor comes
from the raw query result and is never derived from `SidecarChatItem`.

### Add A Targeted Reconciliation Query

Timeline data-change notifications already carry conversation IDs. Add a command that loads the
current projection for a bounded set of persisted conversation IDs:

```rust
pub struct LoadTimelineEntriesRequest {
    pub session_id: String,
    pub conversation_ids: Vec<i64>,
}
```

The command returns entries grouped by conversation row so an update can replace the complete
projection of that row:

```rust
pub struct SidecarTimelineEntry {
    pub conversation_id: i64,
    pub items: Vec<SidecarChatItem>,
}
```

Grouping avoids stale projected parts when an updated conversation expands to a different number
of `ChatItem` rows. Keep request size bounded and deduplicate IDs before querying.

The fallback poller may continue requesting the newest page initially, but its result must be
merged as a tail reconciliation. It must never become a replacement operation. A later optimization
can introduce an `after` cursor query for true incremental polling.

### Preserve Projection Boundary Correctness

Page cursor calculation occurs before `split_conversation_to_chat_items`. A raw page that contains
rows with zero visible items still advances `older_cursor`.

Tool-result hydration must continue to look up its adjacent persisted result independently of the
loaded page boundary. Add a regression test where the assistant tool call is the final row of one
page and its synthetic result is the first row of the next page.

## Frontend Timeline Controller

### Extract Ownership From `SidecarApp`

Create a focused module, for example:

```text
apps/sidecar/src/app/timeline/
  timelineState.ts
  useSessionTimeline.ts
  timelineState.test.mjs
```

`SidecarApp` should consume the controller instead of independently owning `timeline`,
`loadingTimeline`, `loadingOlderTimeline`, and `hasOlderTimeline`.

Recommended state:

```ts
type TimelineWindowState = {
  sessionId: string | null;
  generation: number;
  entries: TimelineEntry[];
  olderCursor: string | null;
  initialStatus: "idle" | "loading" | "ready" | "error";
  olderStatus: "idle" | "loading" | "error";
  firstItemIndex: number;
  olderError: string | null;
};
```

`TimelineEntry` is keyed by persisted `conversationId` and owns every projected item for that row.
The selector flattens entries into the `ChatItem[]` consumed by Virtuoso. Transient stream preview,
context recovery, and run failure rows are appended by `ChatView` after that persisted selector and
never participate in database cursors.

### Encode Explicit State Transitions

Use a reducer or an equivalent pure state machine with these operations:

| Transition | Meaning |
| --- | --- |
| `OPEN_STARTED` | Start a new session generation and clear the old window |
| `OPEN_SUCCEEDED` | Install the newest authoritative page |
| `OPEN_FAILED` | Preserve session ownership and expose a retryable initial error |
| `OLDER_STARTED` | Lock one older-page request for the current cursor |
| `OLDER_SUCCEEDED` | Prepend entries, advance the cursor, and adjust render index |
| `OLDER_FAILED` | Keep current entries/cursor and expose retry |
| `ENTRIES_UPSERTED` | Replace complete changed entries without altering older history |
| `TAIL_RECONCILED` | Merge a newest-page fallback response without shrinking the window |
| `TRUNCATE_SUCCEEDED` | Install the authoritative survivors as a new generation |
| `RESET` | Leave the session and invalidate all outstanding responses |

Every async completion includes the `sessionId` and `generation` captured when the request began.
The reducer ignores a completion that does not match current state.

### Merge And Ordering Rules

- Persisted entry identity is `conversationId`.
- A targeted update replaces the complete entry with that ID.
- Prepend and tail reconciliation deduplicate by `conversationId`.
- Entries are ordered by persisted conversation ID, not fetch completion time.
- Items inside an entry retain the order returned by the backend projection.
- `timelineItemKey` remains the Virtuoso render key for individual projected items.
- An empty projected entry remains in controller state so its cursor/order position is known, even
  though flattening contributes zero rendered items.

The controller must not use a `Set<number>` over flat `ChatItem.id` values as its primary merge
model because several projected items can legitimately share the same conversation ID.

## Virtuoso Integration

### Controlled First Item Index

Initialize each session generation with a large stable base:

```ts
const TIMELINE_INITIAL_FIRST_ITEM_INDEX = 1_000_000;
```

Pass the controller value to Virtuoso:

```tsx
<Virtuoso
  data={persistedAndTransientItems}
  firstItemIndex={firstItemIndex}
  startReached={requestOlder}
  computeItemKey={(_index, item) => timelineItemKey(item)}
/>
```

On `OLDER_SUCCEEDED`, count only newly prepended rendered items and apply atomically:

```ts
firstItemIndex -= addedRenderedItemCount;
```

Virtuoso then preserves the previous first visible item while inserting the historical page above
it. When the user eventually reaches the new top, `startReached` observes a different absolute
index and can request another page.

The base must be guarded against underflow. Rebase only when opening a session generation; a normal
session should never approach one million rendered items.

### Empty Pages And Short Viewports

Track the physical top with `atTopStateChange`. After an older request finishes, automatically
request another page only when all of these are true:

- the viewport is still physically at the top;
- `olderCursor` advanced and is not `null`;
- the previous page added no rendered items or the content still cannot fill the viewport;
- no older request is in flight.

This handles pages dominated by non-rendered synthetic rows without using timers or issuing a
request loop. Stop immediately if the cursor does not advance, and report a pagination invariant
error rather than retrying forever.

### Follow Behavior

Prepending history must never enable auto-follow or scroll to the tail. Appending/upserting live
items follows the existing rule:

- if the user is already following the tail, keep following;
- if the user has scrolled away, preserve their viewport and leave the follow button available.

Transient rows do not change `firstItemIndex` because they are appended, not prepended.

## Live Update Flow

The preferred event path is:

```text
data-changed(conversation IDs)
  -> batch and deduplicate IDs
  -> load projections for those IDs
  -> ENTRIES_UPSERTED(sessionId, generation, entries)
```

The stream cache remains a temporary tail projection. When the corresponding persisted assistant
entry arrives, existing changed-ID logic may remove the stream row, but the persisted update must
go through `ENTRIES_UPSERTED` rather than replacing the timeline window.

Fallback polling becomes:

```text
load newest page
  -> TAIL_RECONCILED
  -> replace overlapping entries and append genuinely new entries
  -> retain every entry older than the returned page
```

Initial session opening is the only normal path that replaces the entire loaded window. Truncation
is the other replacement path because the backend returns an authoritative survivor set.

## Error And End States

Render timeline states explicitly:

- initial load: existing full timeline loading state;
- older load: compact top loader that does not cover the content;
- older failure: top retry action retaining the current viewport and cursor;
- `olderCursor == null`: a subtle `Beginning of conversation` marker;
- invariant failure, such as an unchanged non-null cursor: stop automatic loading and expose retry
  plus diagnostic logging.

Do not infer the beginning of history from item count or from a page shorter than the requested
limit. Only the backend cursor is authoritative.

## Implementation Phases

### Phase 1: Backend Cursor Contract

1. Add `older_cursor` to `SidecarTimelinePage`.
2. Forward core `pagination.next_cursor` from latest and before queries.
3. Accept an opaque string cursor in the older-page command and validate it in Rust.
4. Add core/command tests for 286 rows loaded as 100, 100, and 86 with no duplicates or gaps.
5. Add a boundary fixture containing a non-rendered synthetic row.

This phase can temporarily retain `hasMore` as a derived compatibility field inside the same
change, but frontend migration should use `olderCursor != null`. Remove `hasMore` once all callers
are converted.

### Phase 2: Timeline State Module

1. Implement the pure reducer and selectors.
2. Move initial load, prepend, reset, and truncation state ownership into the controller.
3. Add generation checks to every asynchronous completion.
4. Normalize state by conversation entry and flatten only for rendering.
5. Replace direct `setTimeline` calls in `SidecarApp` with controller operations.

### Phase 3: Virtuoso Prepend Contract

1. Add controlled `firstItemIndex`.
2. Update it atomically with each successful prepend.
3. Track physical top state for empty-page draining.
4. Add beginning, loading, retry, and invariant-error top states.
5. Verify that prepend preserves the previously visible item at the same screen position.

### Phase 4: Incremental Live Reconciliation

1. Add the bounded conversation-ID projection command.
2. Route timeline data-change IDs through `ENTRIES_UPSERTED`.
3. Change fallback polling to `TAIL_RECONCILED`.
4. Keep stream-preview replacement tied to the exact persisted assistant conversation ID.
5. Remove the replacement-oriented `refreshChatSession` path.

### Phase 5: Cleanup

1. Remove `hasOlderTimeline`, `loadingOlderTimeline`, and loose timeline mutations from
   `SidecarApp`.
2. Remove frontend cursor derivation from `ChatItem.id`.
3. Remove obsolete diagnostic logs after the new tests are stable.
4. Document the timeline invariants next to the controller and Rust page contract.

## Test Plan

### Rust Query And Command Tests

- latest page returns the newest 100 rows in ascending display order;
- `older_cursor` points strictly before the oldest raw row in the returned page;
- repeated requests return 100, 100, and 86 rows for a 286-row session;
- concatenated raw IDs contain every row exactly once;
- the final page returns `older_cursor == None`;
- invalid and cross-session cursors fail without returning another session's data;
- raw rows that project to zero or multiple ChatItems do not alter cursor progress;
- a tool-call/tool-result pair split across a page boundary can still hydrate details.

### Timeline Reducer Tests

- opening a session resets entries, cursor, status, index, and generation;
- prepending deduplicates entries and decreases `firstItemIndex` by the number of newly rendered
  items;
- an empty visible page advances the cursor without changing `firstItemIndex`;
- tail reconciliation updates overlap and appends new entries without removing old entries;
- targeted upsert replaces all projected items for one conversation row;
- late responses from an old session or generation are ignored;
- failed older loading preserves entries and cursor for retry;
- truncation replaces the loaded window and invalidates in-flight requests.

### Renderer And End-To-End Tests

- a 286-row session can reach the original user input after loading all three pages;
- each prepend preserves the prior first visible item and its approximate viewport offset;
- scrolling away and returning to the new top loads the next page exactly once;
- a running-session poll after two historical pages does not shrink the timeline;
- new persisted messages append while auto-follow is enabled;
- new persisted messages do not move the viewport while auto-follow is disabled;
- switching sessions during an older-page request cannot display rows from the previous session;
- the true beginning marker appears only after the final cursor becomes null;
- an older-page failure exposes retry without losing the current scroll position.

## Acceptance Criteria

The refactor is complete when:

1. The reported 286-row fixture displays the original input after normal upward scrolling.
2. No timeline request derives its pagination cursor from a rendered `ChatItem`.
3. Virtuoso receives a controlled `firstItemIndex` that changes with every visible prepend.
4. No live refresh path replaces a loaded historical window with the newest fixed-size page.
5. All timeline async completions are rejected when their session generation is stale.
6. Tool-result and multi-item projection boundaries have regression coverage.
7. The UI communicates loading, retry, and the confirmed beginning of the conversation.

## Expected Files

The implementation will primarily touch:

- `apps/sidecar/src-tauri/src/commands.rs`
- `crates/dolores-infra/src/database/crud/conversation.rs`
- the CoreService conversation query surface if a targeted-ID query is added
- `apps/sidecar/src/app/SidecarApp.tsx`
- new files under `apps/sidecar/src/app/timeline/`
- Sidecar unit tests and Rust conversation/query tests

No database schema migration is required. This is an IPC contract, state-ownership, and rendering
behavior refactor.
