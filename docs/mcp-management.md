# Agent-managed MCP services

Status: implemented. This replaces the model-facing `tool_discovery` lifecycle.
The catalogue remains shared metadata; transport and runtime ownership remain
independent from global persistence.

## Contract

The builtin `mcp` tool uses a tagged Rust action enum:

| Action | Required input | Effect |
| --- | --- | --- |
| `list` | optional `query`, `offset`, `limit` | Search saved and temporary definitions without connecting. |
| `register` | `id`, `name`, `server` | Register a temporary definition, discover and load selected tools. |
| `load` | `server_id` | Load an existing saved or root-local definition. |
| `unload` | `server_id` | Remove all or selected tools from the calling Agent's view. |
| `persist` | `server_id`, `revision` | Explicitly save the exact tested configuration. |

`register` additionally accepts `description`, `tags`, `client`, and `tool_names`.
`load` and `unload` also accept remote `tool_names`; omitting them selects all.
An empty register/load selection activates resource access without exposing tools.
The action enum rejects missing fields, invalid actions and unknown arguments.
Transport configuration schemas are generated from the actual Rust types.

Example:

```json
{
  "action": "register",
  "id": "example",
  "name": "Example MCP",
  "server": {
    "type": "streamable_http",
    "config": {
      "url": "https://example.com/mcp",
      "credential": "env:EXAMPLE_MCP_TOKEN"
    }
  }
}
```

The result supplies a configuration revision and exposed/available remote tool
names. Callable names use the stable service ID as their namespace. The next
model request includes the selected tools; the request that registered them keeps
its original frozen declaration set.

```json
{"action":"persist","server_id":"example","revision":"<returned revision>"}
```

All existing transports are supported: `stdio`, `streamable_http`, legacy `sse`,
and the `command` adapter. Stdio/command processes use the existing managed
environment resolver, including selected Node/Python/uv defaults. Package search
and dependency installation use the existing search/script/environment facilities;
`mcp` is responsible for connecting, exposing, testing and saving definitions.

## Runtime and visibility

`ServerDefinition` is immutable: configuration, client policy, connection context,
credential override and revision are bound together. `McpManager` holds a root-local
registry instead of a fixed startup vector. Loading a saved definition reads the
current database, manifest, session policy and Agent-kind policy; an Agent does
not need to restart to discover newly saved services.

Temporary definitions belong to the root Agent family and can be explicitly
loaded by its descendants. Register/load/unload only change the caller's view.
New children inherit the parent's current view with the exact same `Arc<Tool>`
instances. Existing children retain their views. Persisting a definition changes
neither the active connection nor callable names and does not load it into other
Agents automatically.

`McpRuntime` interns one active connection and tool declaration set per service
revision. Its use pins belong to:

- loaded Agent views;
- frozen request plans;
- supervised tool workers whose observers may already have gone away;
- in-progress connection discovery and resource operations.

Unloading the last view therefore cannot invalidate a frozen request or an active
call. Once the final use pin disappears, owned cleanup closes the connection,
removes its canonical tool/resource entries and releases capacity. Reload can
create a fresh supervised generation after cleanup. Failed cleanup retains its
resource and capacity for inspection. Root shutdown closes resources and releases
successfully closed specifications, including unpersisted owned home directories.

The domain identity index holds weak references to capabilities; it enforces
canonical identity without becoming an unrelated permanent owner of every tool
ever loaded. Request plans retain both exact capabilities and MCP use pins.
Resource helper calls resolve their frozen bindings rather than a newer view.

## Verification and persistence

Connection/initialization and `tools/list` do not count as functional verification.
A successful normal MCP tool invocation, or a successful `resources/read`, records
its actual Agent/Run/invocation identity against that immutable definition.
A failed or cancelled call creates no successful verification evidence.
One representative success enables explicit persistence; it does not claim that
every advertised operation was tested.

Changing a temporary configuration requires unloading its old users first. The
new revision starts without the previous revision's test evidence. A saved ID is
never overwritten by `register`, and `persist` requires the exact revision.
Concurrent roots saving different definitions under one ID produce a conflict.
Matching persistence retries are idempotent, including after restart when the
stored evidence still matches the configuration revision.

Before `persist`, registration writes no global service, credential or tool-directory
rows. Dialogue and execution evidence are still recorded normally in the session.
Draft home directories may hold runtime files; the definition owns their cleanup.
Persist retains the same home so tested relative assets and running processes do
not change location. Settings edits preserve that existing home.

Explicit persistence performs the following steps:

1. Check the configuration identity and successful verification evidence.
2. Acquire the SQLite writer and reject conflicting global registrations.
3. Publish/sync the manifest before inserting its registration.
4. Commit `mcp_servers` and `mcp_verifications` together.
5. Refresh the global tool catalogue from observed metadata, when available.
6. Broadcast lightweight directory/settings invalidations after data is queryable.

An unobserved cache never replaces a saved service's catalogue with an empty list.
A lost commit acknowledgement may retain an orphan directory, but cannot delete
files that a committed registration might reference.

Temporary bearer credentials are injected directly into connection resolution.
The settings Test operation no longer inserts/replaces global credentials and
then attempts to restore them. Concurrent probes using the same credential ID
remain independent. HTTP credentials may reference an existing stored credential
or `env:VARIABLE`; environment references survive settings roundtrips without
copying token values into the configuration database.

## Implementation and validation

- `tools/mcp/management/contract.rs`: enum input and generated transport schemas.
- `tools/mcp/management/actions.rs`: definition discovery, registration and views.
- `tools/mcp/definition.rs`: immutable definitions and verification observations.
- `tools/mcp/runtime.rs`: shared connection use and retirement.
- `tools/mcp/persistence.rs`: explicit promotion and conflict handling.
- `tools/{scope,plan,invocation,runtime}.rs`: frozen ownership and supervision.
- `dolores-server/application/mcp.rs`: memory-only probe credentials.

Tests cover temporary versus saved state, real invocation verification, revision
changes, idempotency across restart, two-root conflicts, exact parent/child
instance inheritance, frozen requests after unload, dropped waiters, resource
capacity reuse, failed calls, and unpersisted directory cleanup. Server tests
exercise concurrent credential probes and a complete Responses-driven Agent that
registers, calls, persists and completes using the newly available tool.
