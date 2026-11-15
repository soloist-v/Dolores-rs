# PFS Terminal Output Rendering Plan

## Goal

Add a terminal-screen snapshot operation to the Dolores `terminal` tool so callers can read
interactive PTY/ConPTY output as ordinary text and newlines instead of receiving raw VT control
sequences.

The feature must preserve the properties that make PFS useful:

- programs still run inside a real PTY or ConPTY and remain interactive;
- the exact merged output stream remains available for diagnostics and future renderers;
- `spawn`, `send`, `wait`, and `key` return a rendered screen by default, with raw byte-tail output
  available through an explicit `output=tail` or the dedicated `tail` action;
- rendering is correct across output chunks, cursor movement, screen clearing, alternate screens,
  and terminal resize events;
- a rendered snapshot has explicit source-offset semantics and is not presented as an append-only
  byte range.

## Decision Summary

- Every process gets one eager, process-bound `VirtualTerminal` configured with its PTY rows and
  columns.
- The unchanged raw `stdout` file remains authoritative; only bytes successfully appended there are
  fed into the VT.
- Output, resize, and exit-drain events are ordered per process so the live screen can be reproduced.
- `ProcessManager` owns live snapshots, final snapshot persistence, and historical replay.
- Dolores adds a dedicated `screen` action while preserving existing raw `tail` behavior.
- Attached output defaults to `screen` consistently across `spawn`, `send`, `wait`, and `key`.
- The first implementation is a concrete vt100-backed wrapper; no trait is added until a second VT
  implementation exists.

## Non-Goals

The first implementation will not:

- replace PTY/ConPTY execution with ordinary stdout/stderr pipes;
- make every program disable colors or progress output through environment variables;
- convert the persisted raw stream into a plain-text log;
- expose a full interactive terminal widget in Sidecar;
- promise that the current screen is a complete historical transcript;
- implement a second append-only `plain` transcript mode.

A plain transcript can be added later as another action, but it has different carriage-return,
backspace, and history semantics from a terminal screen and should not be conflated with this work.

## Current State

PFS launches programs through a PTY on Unix and ConPTY on Windows. Both platform readers append the
bytes they receive directly to the process `stdout` file:

- `crates/pfs/crates/pfs-server/src/process/unix.rs`;
- `crates/pfs/crates/pfs-server/src/process/windows.rs`;
- `crates/pfs/crates/pfs-server/src/file_writer.rs`.

The Dolores tool resolves that file from `running`, `history`, or the legacy process directory and
reads byte ranges directly in `crates/dolores-infra/src/tools/pfs/tail.rs`. The same helper supplies
the tail included by `spawn`, `send`, `wait`, and `key`.

`expect` already retries matching against a locally stripped string after raw matching fails. That
stripper is intentionally lossy and stateless. It handles common escape sequences well enough for
text matching, but it does not reconstruct terminal state and is not suitable for rendering:

- cursor movement and erase commands are discarded rather than applied;
- carriage returns and backspaces do not update a logical screen;
- a byte-range read can begin in the middle of a VT sequence;
- the visible result depends on output before the requested tail range.

The existing response offsets describe bytes in the raw `stdout` file:

```json
{
  "content": "...",
  "start_offset": 1024,
  "end_offset": 2048,
  "total_bytes": 4096,
  "truncated": true,
  "path": ".../stdout"
}
```

These semantics remain unchanged when raw tail output is explicitly requested.

## API Decision

### Dedicated Screen Action

`tail` and `screen` expose different data models and therefore use separate actions:

```json
{"action":"tail","pid":"...","since_offset":4096}
{"action":"screen","pid":"...","lines":20}
```

- `tail` always returns a byte range from authoritative raw stdout and keeps its existing response;
- `screen` always returns the current VT viewport derived from the complete terminal state;
- `screen` accepts `pid` and optional `lines`, but rejects `bytes`, `since_offset`, `output`,
  `rows`, and `cols`;
- the removed `render` argument is rejected with guidance to use `action=screen` or
  `output=screen`.

Keeping the actions separate avoids ignored arguments and prevents screen state from being mistaken
for an append-only byte window.

### Attached Output Selection

`spawn`, `send`, `wait`, and `key` already return an observation after performing their command.
They accept an optional `output` selector:

| Value | Meaning |
| --- | --- |
| omitted, `null`, or `"screen"` | Return a nested `screen` snapshot |
| `"tail"` | Return the existing nested raw `tail` response |

With screen output, including the default when `output` is omitted, `bytes` and `since_offset` are
rejected before the command executes; callers must explicitly select `output=tail` to use them.
`lines` crops the rendered screen. `tail`, `screen`, `status`, `list`, `resize`, and `stop` reject
`output`.

### Screen Response

The dedicated action returns:

```json
{
  "ok": true,
  "action": "screen",
  "pid": "...",
  "path": ".../stdout",
  "screen": {
    "content": "Build complete\nReady",
    "source_end_offset": 8192,
    "source_total_bytes": 8192,
    "rows": 24,
    "cols": 80,
    "snapshot_source": "live",
    "replay_exact": true,
    "path": ".../stdout"
  }
}
```

An attached `output=screen` response uses the same nested `screen` object and omits `tail`.

Definitions:

- `content` is plain UTF-8 text produced from the vt100 screen;
- `source_end_offset` is the raw stdout byte offset incorporated into the snapshot;
- `source_total_bytes` is the raw stdout length observed when the response was built;
- `rows` and `cols` are the dimensions used by the renderer;
- `snapshot_source` identifies a `live`, `persisted`, or `replayed` snapshot;
- `replay_exact` is false only for legacy replay without a complete resize-event history;
- `path` continues to point at the authoritative raw stream.

Do not reuse `start_offset`, `end_offset`, or `truncated` in a screen response. Those fields describe a
selected byte interval and would be misleading for a viewport derived from all prior input. Raw
`tail` retains them unchanged.

### Text Normalization

The renderer must return terminal contents, not formatted VT output. After obtaining the vt100
screen contents:

1. preserve leading spaces and internal blank lines because they may carry layout meaning;
2. remove trailing spaces from each row;
3. remove trailing empty rows;
4. join rows with `\n`;
5. do not include ANSI/VT control sequences, cursor state, colors, or hyperlinks.

An empty screen returns an empty string.

## Storage Decision

Keep `stdout` as the authoritative raw PTY/ConPTY byte stream. Do not strip or rewrite it.

Reasons:

- VT sequences may be split across arbitrary read chunks;
- raw offsets currently drive `since_offset` and `expect` match locations;
- exact output is needed to reproduce parser bugs;
- a future renderer may need information discarded by the current vt100 version;
- screen rendering is a projection, not a replacement for process output.

Add derived terminal state files for completed-process and recovery support:

```text
{proc_dir}/
  stdout
  terminal_screen.json
  terminal_events.jsonl
  pty_size
  status
  ...
```

Suggested snapshot shape:

```json
{
  "version": 1,
  "source_end_offset": 8192,
  "rows": 24,
  "cols": 80,
  "content": "Build complete\nReady",
  "replay_exact": true
}
```

The snapshot is derived data. Failure to write it must not fail or terminate the managed process.
It may be regenerated from raw output when enough metadata exists.

## Rendering Architecture

### Process-Bound Virtual Terminal

Every PFS process eagerly owns one `VirtualTerminal`. It is created before the operating-system
process is spawned, shared with the platform I/O task, and retained by `ProcessHandle` for live
queries:

```rust
pub struct VirtualTerminal {
    parser: vt100::Parser,
    source_end_offset: u64,
    rows: u16,
    cols: u16,
}

pub struct VirtualTerminalConfig {
    pub rows: u16,
    pub cols: u16,
    pub scrollback_rows: usize,
}

impl VirtualTerminal {
    pub fn new(config: VirtualTerminalConfig) -> Self;
    pub fn process(&mut self, data: &[u8]);
    pub fn resize(&mut self, rows: u16, cols: u16);
    pub fn snapshot(&self) -> TerminalScreenSnapshot;
    pub fn source_end_offset(&self) -> u64;
}

#[derive(Clone, Debug, Serialize)]
pub struct TerminalScreenSnapshot {
    pub content: String,
    pub source_end_offset: u64,
    pub rows: u16,
    pub cols: u16,
    pub source: TerminalSnapshotSource,
    pub replay_exact: bool,
}
```

`VirtualTerminal` is synchronous and contains no file, process, Tokio, or tool concerns. The
`vt100::Parser` type stays private to `pfs-server`; callers receive only the neutral snapshot.
Start with this concrete wrapper rather than a trait object. Introduce a `VirtualTerminal` trait or
implementation enum only when PFS actually supports a second terminal implementation.

The initial implementation is the VT100/xterm-compatible profile already implied by
`TERM=xterm-256color`. API dimensions use terminal terminology: `cols` is width and `rows` is
height. Construction and every later resize validate both values against the same PFS limits.
`scrollback_rows` is the VT cache-capacity control; screen rendering uses `0` by default because
raw history already lives in `stdout` and the tool returns only the visible viewport. Explicit
values are capped at 10,000 rows, and terminal rows/columns are clamped to at least 1.

The ownership shape is:

```rust
pub struct ProcessHandle {
    // existing fields...
    pub terminal: Arc<tokio::sync::Mutex<VirtualTerminal>>,
}
```

`ProcessManager::spawn` must construct the terminal before calling `process::spawn_process`, pass a
clone into the platform process task, and then store the same instance in `ProcessHandle`. Creating
it only when the handle is registered would lose output emitted immediately after spawn.

The offset-zero resize event must be written with the other initial process files before the child
is launched. This makes even a process that emits output and exits immediately replayable from its
original dimensions.

Eager ownership is intentional. It gives every process one consistent terminal state regardless of
whether `screen` has been requested yet, avoids a lossy mid-stream initialization path,
and has bounded memory cost because screen rows, columns, and scrollback are bounded.

### Output Commit Contract

Raw `stdout` remains the source of truth. The platform I/O path commits each output chunk in this
order:

1. append the unchanged bytes to `stdout` and flush the userspace file buffer;
2. determine exactly how many bytes were committed;
3. call `VirtualTerminal::process` with that committed prefix; the method advances
   `source_end_offset` by the same byte count.

`file_writer::append_output` should therefore return a committed byte count or committed offset
range instead of only `Result<()>`. If a write partially succeeds, only the observable prefix is
processed. If no byte is committed, the live VT remains unchanged. This guarantees:

```text
terminal.snapshot().source_end_offset <= metadata(stdout).len()
```

There must be only one stdout writer per process. A screen snapshot may briefly lag behind the raw
file while a chunk is being parsed, but it can never claim bytes that are not present in the raw
file. Rendering failure must not alter or roll back raw output.

The platform code should expose one small helper for the repeated commit operation rather than
implementing different ordering in `unix.rs` and `windows.rs`:

```rust
async fn commit_terminal_output(
    proc_dir: &Path,
    terminal: &Mutex<VirtualTerminal>,
    data: &[u8],
) -> anyhow::Result<()>;
```

The helper does not make `VirtualTerminal` itself asynchronous; it coordinates persistence around
the synchronous state object.

### Do Not Parse Only The Requested Tail

The renderer must never pass only `len - bytes..len` or `since_offset..len` into vt100. Terminal
state depends on preceding input, including:

- cursor coordinates;
- saved cursor state;
- scroll regions;
- active primary or alternate screen;
- erase and insert operations;
- line wrapping and terminal dimensions.

Parsing an arbitrary suffix can leak partial escape sequences and produce a screen that looks valid
but is semantically wrong.

### Snapshot API

Expose one `ProcessManager` method for live and historical snapshots:

```rust
pub async fn terminal_screen(
    &self,
    proc_base: &str,
    pid: Pid,
) -> anyhow::Result<TerminalScreenSnapshot>;
```

`PfsToolRuntime` already owns the same `Arc<ProcessManager>` used to launch the process, so Dolores
can request a live snapshot without adding a new external IPC round trip.

For a live process, the method clones the terminal `Arc` while holding the group map lock, releases
the map lock, and only then locks the terminal to build a snapshot. It must not hold group/process
registry locks while formatting screen contents. If no live handle exists, this same method owns
the persisted-snapshot and replay path described below. Dolores must not duplicate terminal replay
logic.

### Resize Ordering

Rendering with only the latest `pty_size` is insufficient. Output produced at 80 columns and replayed
later at 120 columns can wrap differently.

When a live process receives `StdinMessage::Resize(rows, cols)`, the real PTY/ConPTY and the
`VirtualTerminal` must change dimensions at the same point in the ordered output stream.

Windows already handles output and stdin messages in one `select` loop. The Unix implementation
currently splits PTY reading and stdin/resize into separate tasks; it should be refactored so output
commit and resize handling are serialized by one per-process I/O coordinator. A mutex alone is not
enough if one task reads bytes before resize but only acquires the mutex afterward, because those
old-size bytes could then be parsed at the new size.

For a resize event, while output processing cannot interleave:

1. capture the current terminal `source_end_offset`;
2. apply the OS PTY/ConPTY resize;
3. call `VirtualTerminal::resize` with the same dimensions;
4. append a resize event at the captured raw offset;
5. update the current `pty_size` file.

The VT lock should cover steps 2 and 3 so a concurrent snapshot cannot observe the parser and real
terminal deliberately transitioning at different times. File persistence may follow, but the I/O
coordinator must not process another output chunk until the resize event has been recorded or its
failure has been logged.

### Process Exit

Before a process handle is removed or its directory moves from `running` to `history`:

1. drain the final readable PTY/ConPTY output;
2. obtain the final rendered screen snapshot;
3. atomically write `terminal_screen.json` through a temporary sibling and rename;
4. update final process status;
5. archive the process directory.

The existing Unix path aborts the read task when the child exits. This work must verify that pending
PTY bytes are drained before the final snapshot; otherwise both raw stdout and screen output can lose
the process tail. The Windows path also leaves its read loop as soon as the wait branch wins, so both
platform implementations need an explicit EOF drain, with a bounded timeout for broken PTY drivers,
before status finalization and snapshot persistence.

### Historical And Recovered Processes

For a process no longer present in the in-memory manager:

1. read `terminal_screen.json` when its `source_end_offset` matches the current stdout length;
2. if the snapshot is absent or stale, replay raw stdout from offset zero using `pty_size`;
3. return the replayed result and best-effort refresh the snapshot atomically.

Replay using only the final dimensions cannot reproduce intermediate resize behavior exactly. Store
the resize sequence in:

```text
terminal_events.jsonl
```

The first event preserves the initial dimensions at offset zero, and each later event records the
raw offset before the resize becomes active:

```json
{"version":1,"type":"resize","offset":0,"rows":24,"cols":80}
{"version":1,"type":"resize","offset":4096,"rows":40,"cols":120}
```

Replay constructs the same `VirtualTerminal` from the first event, processes stdout segments
between later events, and calls `resize` at each recorded offset. `terminal_screen.json` is the fast
path; raw stdout plus resize events are the recovery path. The existing `pty_size` file remains the
latest size for compatibility and status display; it is not sufficient for exact replay. Old
process directories without resize events remain readable, but their replay is explicitly marked
best effort if a final valid snapshot is unavailable.

The event and snapshot formats need a version field. `vt100` remains an implementation detail: no
serialized parser state is persisted, which keeps recovery independent of crate internals and
allows future renderer upgrades by replaying raw data.

## Dolores Tool Refactor

Keep raw tail reading and screen snapshots in separate modules:

```text
tools/pfs/tail.rs    raw stdout byte-tail action and helpers
tools/pfs/screen.rs  rendered viewport action and response builder
tools/pfs/output.rs  attached output=tail|screen selection
```

The attached-output reader is process-aware because screen snapshots come from `ProcessManager`:

```rust
async fn read_output(
    runtime: &PfsToolRuntime,
    pid: Pid,
    path: &Path,
    args: &Value,
) -> anyhow::Result<TerminalOutput>;
```

The helper dispatches as follows:

- `output=tail`: call the existing byte-tail implementation unchanged;
- omitted `output` or `output=screen`: ask `ProcessManager::terminal_screen` for a live or historical
  snapshot and format it into the tool response.

`spawn`, `send`, `wait`, and `key` attach the result under the helper-selected `tail` or `screen`
field. The direct `tail` and `screen` actions bypass this selector and retain single-purpose
contracts.

Keep waiting and expectation matching independent from screen output. `expect` continues to scan
raw output using its current raw-offset contract; `output` controls only the observation included in
the returned tool result.

## Suggested Code Layout

Keep the terminal domain inside `pfs-server`:

```text
crates/pfs/crates/pfs-server/src/
  terminal.rs          VirtualTerminal, snapshot normalization, raw replay
  terminal_store.rs    snapshot/event serialization and atomic writes
  process/mod.rs       shared terminal type passed to platform tasks
  process/unix.rs      ordered Unix PTY output/input/resize loop
  process/windows.rs   ordered ConPTY output/input/resize loop
  process_manager.rs   live/history terminal_screen API
  group.rs             ProcessHandle owns the shared terminal
  file_writer.rs       raw append with committed-byte reporting
```

Do not put VT rendering in `dolores-core/src/tools/pfs/tail.rs`. `screen.rs` owns snapshot formatting
and `output.rs` owns attached-output selection.

## Dependency Placement

Add `vt100` to `crates/pfs/crates/pfs-server/Cargo.toml`, because the platform capture tasks and
live process state are owned by `pfs-server`. Dolores should consume a neutral snapshot type exposed
by `pfs-server`, not depend on vt100 internals merely to display the result.

Define the snapshot type in `pfs-common` only if it must cross the external PFS protocol. For the
initial embedded Dolores path, a public serializable type in `pfs-server` is sufficient.

Use the workspace's vt100 0.16 dependency and document behavior relied on for alternate-screen
handling, resize, scrollback, and Unicode width.

## Error Semantics

- The removed `render` argument is an argument error with migration guidance.
- An unknown `output` value is an argument error.
- `output=screen` with `bytes` or `since_offset` is an argument error.
- `action=screen` with `bytes`, `since_offset`, or `output` is an argument error.
- A live snapshot-generation failure returns a tool error; it must not stop the process.
- A missing historical snapshot triggers replay rather than immediate failure.
- A stale snapshot that cannot be replayed returns an explicit error instead of silently returning
  stale content.
- Raw mode remains available even when rendering fails.
- Snapshot persistence errors are logged and surfaced in diagnostics but do not change process exit
  status.
- A resize-event persistence failure marks historical replay as unavailable for that process. The
  live VT and a valid final snapshot may still be used, but PFS must not later label an incomplete
  event replay as exact.

## Resource Limits

vt100 screen state is bounded by rows, columns, and configured scrollback. Use zero or a small bounded
scrollback for `screen` mode because only the visible viewport is returned.

Protect historical replay from unbounded memory use:

- stream raw stdout through the parser instead of loading the complete file;
- cap each read buffer independently of total file size;
- enforce existing legal terminal dimension bounds;
- run large historical replay in `spawn_blocking` if profiling shows that parser CPU time delays the
  async runtime;
- cache only live parser state and persisted final snapshots initially.

Do not apply `max_tail_bytes` to parser input. Doing so would make rendering cheaper by making it
incorrect.

## Compatibility And Migration

No database migration is required.

Existing process directories remain readable:

- missing `terminal_screen.json` means the process predates rendering support;
- raw mode reads the existing `stdout` exactly as before;
- the screen action performs best-effort full replay using persisted `pty_size` when the process predates
  `terminal_events.jsonl`;
- no existing stdout file is renamed or rewritten.

Changing attached output to default to `screen` is an intentional tool-contract change. Callers
that require raw bytes and byte offsets must explicitly choose `output=tail` or use `action=tail`.
Supplying tail-only parameters never implicitly changes the output mode.
The short-lived `render` prototype is intentionally removed rather than retained as an alias.

Do not change the meaning of `path`: it continues to reference raw stdout. Add a separate
`snapshot_path` only if exposing the derived JSON file is useful for diagnostics.

## Implementation Phases

### Phase 1: Virtual Terminal Domain

1. Add vt100 to `pfs-server`.
2. Implement the concrete `VirtualTerminal` wrapper and neutral snapshot type.
3. Implement text normalization and streaming replay from raw bytes plus resize events.
4. Add focused VT unit tests before changing process lifecycle code.

This phase establishes one tested state machine for both live rendering and historical recovery.

### Phase 2: Process Lifecycle Integration

1. Create the shared `VirtualTerminal` before process spawn and store it in `ProcessHandle`.
2. Change raw append to report committed bytes and feed exactly those bytes to the VT.
3. Serialize output and resize events in both platform I/O paths.
4. Persist the initial size and later resize events with raw offsets.
5. Drain final PTY/ConPTY bytes before status finalization.
6. Atomically persist `terminal_screen.json` before process-directory archival.

After this phase, every process has a complete live VT and a recoverable final state, even though no
tool API exposes it yet.

### Phase 3: ProcessManager And Tool API

1. Expose `ProcessManager::terminal_screen` for both live and historical processes.
2. Add and validate the dedicated `screen` action.
3. Add `output: "tail" | "screen"` to spawn, send, wait, and key.
4. Implement the nested screen response and post-render `lines` cropping.
5. Preserve raw mode response shape and bytes exactly.
6. Verify archive, stale cleanup, and orphan-recovery paths preserve derived files.

### Phase 4: Optional Plain Transcript

Only if product usage shows that screen snapshots are insufficient for log analysis:

1. add a dedicated `transcript` action;
2. define carriage-return and backspace transcript policy explicitly;
3. share a standards-compliant VT parser rather than the current ad hoc escape skipper;
4. retain raw byte offsets or introduce clearly separate transcript offsets.

## Test Plan

### Unit Tests

Render fixtures that cover:

- SGR color sequences produce plain text;
- OSC title and hyperlink sequences do not leak into content;
- carriage-return progress updates leave only the visible latest value;
- cursor-left/right/up/down operations modify the expected cells;
- erase-line and erase-screen operations remove prior content;
- primary and alternate screen transitions follow the selected vt100 behavior;
- UTF-8 code points split across input chunks render correctly;
- wide characters and combining marks preserve expected alignment;
- an escape sequence split across chunks is handled correctly;
- resize changes subsequent wrapping;
- replaying raw chunks and resize events produces the same snapshot as live processing;
- row trimming preserves leading and internal layout while removing trailing blank rows.

### Tool Contract Tests

- `tail` returns the exact existing raw response shape;
- `screen` returns no ESC or other disallowed control characters;
- `screen` rejects byte-tail arguments;
- omitted or null `output` returns a nested `screen` response;
- explicit `output=tail` preserves raw byte ranges and omits `screen`;
- `output=screen` returns `screen` and omits `tail`;
- invalid output combinations are rejected before spawn/send side effects;
- legacy `render` is rejected with migration guidance;
- `lines` crops after screen rendering;
- `source_end_offset` never exceeds durable stdout length;
- spawn, send, wait, and key apply the same attached-output semantics;
- expect behavior and raw match offsets remain unchanged.

### Lifecycle Tests

- a process that emits output immediately after spawn does not lose its first chunk;
- repeated live screen reads process only newly appended bytes;
- a partial or failed raw write never advances the VT beyond stdout length;
- resize followed by output uses the new dimensions;
- output already observed before resize is rendered at the old dimensions;
- exit preserves the final bytes and writes a matching snapshot;
- Unix and Windows both drain output that arrives concurrently with process exit;
- moving a process from running to history does not change rendered content;
- missing or stale historical snapshots are replayed;
- orphan cleanup leaves raw output readable even if snapshotting failed.

### Cross-Platform Integration Tests

On Windows ConPTY and Unix PTY, spawn a fixture program that emits deterministic VT operations and
assert both:

- raw mode contains the original control sequences;
- the screen action contains the expected plain viewport.

Avoid relying only on shell color flags; the fixture must emit VT bytes directly so platform and
environment differences do not weaken the test.

## Acceptance Criteria

The feature is complete when:

- spawn, send, wait, and key without `output` consistently return `screen`;
- callers can request the dedicated `screen` action;
- spawn, send, wait, and key can attach `output=screen` when a second call is undesirable;
- screen content contains ordinary text and newlines without raw VT sequences;
- cursor movement, erase operations, carriage returns, alternate screens, and resize are applied by
  vt100 rather than stripped heuristically;
- live reads do not replay an ever-growing stdout file after live state is implemented;
- historical completed processes return their persisted final screen or an explicitly identified
  replay result;
- raw stdout remains authoritative and accessible;
- offset metadata cannot be confused with offsets into rendered text;
- focused unit, tool-contract, lifecycle, and Windows/Unix integration tests pass.
