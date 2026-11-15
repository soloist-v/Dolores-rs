# Tool Origin And Icon Catalog

Status: historical design, superseded by the implemented conversation storage redesign.

2026-10-29: [Conversation storage redesign](conversation-storage-redesign.md) supersedes this
document's mutable origin-based historical lookup. The new target keeps one SQLite per session,
stores immutable tool snapshots and icon resources in dedicated tables, and resolves historical
calls through their frozen request bindings. The replacement is implemented; see its implementation and validation record in section 18. The remainder records
the previous design and must not be treated as the target persistence contract.

## Decision

Dolores stores tool presentation metadata once per tool in each session database. Conversation
messages do not store icon payloads.

Every `ToolHandler` exposes:

- a stable `ToolOrigin` describing where the registered tool came from;
- zero or more icon descriptors;
- the existing emoji fallback.

Immediately after `ToolSet::create_tools` has produced the session's `ToolRegistry`, the agent
factory synchronizes the registry's presentation snapshots into the session-scoped `tool_catalog`
table. Each assistant tool call stores only its structured origin and emoji in `ext_data`.

The Sidecar renderer extracts and deduplicates origins from each timeline page, calls the
CoreService-backed `query_tool_icons` Tauri command once per session, and caches the results. The
rendering priority is:

1. a theme-compatible tool icon from `tool_catalog`;
2. the emoji stored with the tool call;
3. the generic `U+26A1` fallback.

This design deliberately avoids a `spawner()` method. Rendering needs stable provenance data, not
a live reference to the object that constructed a tool.

## Core Types

Dolores defines serializable presentation types without exposing rmcp model types through the
generic handler contract:

```rust
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolOrigin {
    BuiltIn {
        tool_name: String,
    },
    Mcp {
        server_id: String,
        remote_tool_name: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolIcon {
    pub src: String,
    pub mime_type: Option<String>,
    pub sizes: Option<Vec<String>>,
    pub theme: Option<ToolIconTheme>,
}
```

`ToolOrigin` identifies the logical source rather than the registered name. MCP origins use the
stable installed-server id and unsanitized remote tool name, so name sanitization and collision
handling do not affect historical lookup.

`ToolHandler::origin()` defaults to `BuiltIn { tool_name: self.name() }` and
`ToolHandler::icons()` defaults to `None`. `McpTool` overrides both methods with metadata captured
from `tools/list`. `icons()` returns `Option<&[ToolIcon]>` to avoid allocating during registry
inspection.

## Session Catalog

Every session conversation database contains:

```sql
CREATE TABLE IF NOT EXISTS tool_catalog (
    origin_json      TEXT PRIMARY KEY NOT NULL,
    registered_name TEXT NOT NULL,
    emoji            TEXT NOT NULL,
    icons_json       TEXT NOT NULL DEFAULT '[]',
    active           INTEGER NOT NULL DEFAULT 1,
    first_seen_at    TEXT NOT NULL,
    last_seen_at     TEXT NOT NULL
);
```

Catalog synchronization is transactional:

1. Mark existing rows inactive.
2. Upsert every current registry snapshot and mark it active.
3. Preserve `first_seen_at` on conflict and update `last_seen_at`.
4. Commit only after all snapshots have been written.

Inactive rows are never deleted during initialization. Historical assistant messages can therefore
resolve icons even after a tool or MCP server is removed. An empty registry intentionally marks all
existing rows inactive without deleting them.

Catalog persistence is part of agent initialization. A synchronization failure prevents the agent
from becoming runnable, avoiding new calls whose origins were not persisted.

## Conversation Metadata

Each assistant message snapshots presentation data by tool call id:

```json
{
  "is_end_assistant_message": true,
  "tool_calls": {
    "call_123": {
      "emoji": "\uD83D\uDD0C",
      "origin": {
        "kind": "mcp",
        "server_id": "github",
        "remote_tool_name": "search_code"
      }
    }
  }
}
```

The origin comes from the resolved handler at the same point as the emoji. Unknown tool names store
the generic emoji and omit origin. Existing messages without origin remain valid and use their
stored emoji. Icon arrays and image payloads are never duplicated into messages.

## Query And Rendering Flow

`CoreService::query_tool_icons(session_id, origins)` opens the session database and performs one
`IN` query over the serialized origins. The Tauri command returns only `origin + icons`; emoji stays
in message metadata.

For every main or subagent timeline page, the renderer:

1. Parses `metadata.tool_calls[tool_call_id].origin` as a typed origin.
2. Groups missing origins by session and deduplicates them.
3. Calls `query_tool_icons` once for each involved session.
4. Caches returned rows and missing rows per session.
5. Selects an icon for the active light or dark theme.
6. Falls back to the persisted emoji when no icon exists or image loading fails.

The cache is cleared before operations that can recreate a stopped agent and resynchronize its tool
catalog. The image slot has fixed dimensions, so icon loading and fallback do not move the tool row.

## Compatibility And Scope

- The table is added with `CREATE TABLE IF NOT EXISTS`; existing tables and messages are unchanged.
- Catalog rows store icon descriptors, not downloaded image bytes.
- MCP icon fields are copied from rmcp discovery data; an unsupported or failed image degrades to
  emoji in the renderer.
- The first implementation has `BuiltIn` and `Mcp` origins. New stable sources should add explicit
  enum variants when their handler type is introduced.
- Server-manifest icon fallback and a global downloaded-image cache are outside this implementation.

## Verification

Coverage includes:

- registry presentation snapshots;
- origin and emoji snapshots for parallel tool-call metadata;
- MCP icon conversion;
- repeated catalog upserts, empty lookups, and inactive historical records;
- frontend origin parsing, stable keys, and theme selection;
- TypeScript production compilation and Sidecar frontend tests.

Required release checks:

```text
cargo fmt --all
cargo test -p dolores-core
cargo check --workspace --all-targets
npm test --prefix apps/sidecar
npm run build --prefix apps/sidecar
git diff --check
```

## Acceptance Criteria

- Every registered tool produces a stable origin snapshot.
- MCP tool icons returned by `tools/list` survive registry initialization.
- Icon descriptors are stored once per session catalog entry, not once per invocation.
- Conversation `ext_data` contains origin and emoji but no icon array or image payload.
- Historical tool cards do not require a live registry or MCP connection.
- Reinitializing a session preserves presentation rows referenced by old messages.
- Conversation pages resolve icons without per-card database or IPC requests.
- The renderer consistently falls back from icon to emoji to `U+26A1`.
