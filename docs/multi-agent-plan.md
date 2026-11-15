# Multi-Agent Plan

Historical design. Agent lifecycle, cancellation, supervision and inheritance are now defined by [the Agent runtime redesign](agent-runtime-redesign.md). In particular, the registry-factory approach below is superseded: descendants inherit the actual parent's canonical tool instances by identity and never rebuild them from configuration. This document records earlier decisions, not the current target contract.

## Summary

Dolores should support multi-agent execution through a small actor-style runtime:

- `AgentFactory` creates fully configured `AutonomousAgent` instances.
- `AgentManager` only manages already-created agents.
- `AgentHandle` is the communication surface for sending user input to a running agent.
- Each input request owns a `oneshot` reply so callers can await the matching `AgentRunResult`.
- One-shot subagents use the same runtime path as future persistent/background agents.

The first implementation should keep the system simple: one agent processes one request at a time, requests are queued, and each request returns either a final answer or an error.

## Goals

- Make `AgentManager` a lifecycle and communication manager, not an agent factory.
- Let `AutonomousAgent` own identity and reusable conversation state.
- Let `AgentHandle` support continued communication through `send(input)`.
- Reuse the same manager/handle model for one-shot subagents and future background agents.
- Represent subagents with the same `AgentFactory` type, using subagent-specific runtime parameters.
- Build a fresh `ToolRegistry` for each agent instead of cloning handler-backed `ToolSpec` values.
- Keep all agent actors owned by `AgentManager`; do not transfer running actors to external owners.
- Automatically unregister agents from `AgentManager` when their actor task exits.
- Remove `AgentSpawnRequest` as the public creation path.
- Avoid exposing low-level logging objects such as `RunLog` through manager APIs.

## Non-Goals

- No concurrent execution of multiple inputs inside the same agent.
- No agent-to-agent free-form conversation in the first version.
- No shared writable state coordination between agents in the first version.
- No complex scheduling, prioritization, cancellation, or supervision tree in the first version.
- No UI-first background agent dashboard in the first version.

## Target Design

### AutonomousAgent

`AutonomousAgent` should expose a stable id:

```rust
impl AutonomousAgent {
    pub fn id(&self) -> &str;

    pub async fn run_with_stop(
        &mut self,
        input: OneOrMany<UserContent>,
        stop_requested: Option<Arc<AtomicBool>>,
    ) -> Result<AgentRunResult>;
}
```

The agent keeps its own context, factory, execution agent, recovery memory, and logging setup. Reusing the same `AutonomousAgent` across multiple `send` calls means the conversation state remains continuous.

### AgentCommand

Each command sent to a managed agent should include its own reply channel when a response is expected:

```rust
pub enum AgentCommand {
    Run(AgentRunRequest),
    Stop(oneshot::Sender<Result<()>>),
}

pub struct AgentRunRequest {
    pub input: OneOrMany<UserContent>,
    pub stop_requested: Option<Arc<AtomicBool>>,
    pub reply: oneshot::Sender<Result<AgentRunResult>>,
}
```

This gives each run request a direct response path. The result is the final answer or error for that exact input. Stop is also routed through the actor, so stopping an agent does not mutate the manager map from outside the actor lifecycle.

### AgentHandle

`AgentHandle` is the public communication API:

```rust
pub struct AgentHandle {
    id: String,
    tx: mpsc::Sender<AgentCommand>,
}

impl AgentHandle {
    pub fn id(&self) -> &str;

    pub async fn send(
        &self,
        input: OneOrMany<UserContent>,
    ) -> Result<AgentRunResult>;

    pub async fn send_with_stop(
        &self,
        input: OneOrMany<UserContent>,
        stop_requested: Option<Arc<AtomicBool>>,
    ) -> Result<AgentRunResult>;

    pub async fn stop(&self) -> Result<()>;
}
```

The handle may also expose read-only display references if needed:

```rust
pub struct AgentLogRef {
    pub id: String,
    pub session_db_path: PathBuf,
    pub conversation_path: PathBuf,
}
```

This can replace or simplify the current `AgentRunRef`.

### AgentManager

`AgentManager` should accept an already-created agent:

```rust
impl AgentManager {
    pub fn spawn(&self, agent: AutonomousAgent) -> Result<AgentHandle>;
    pub fn get(&self, id: &str) -> Option<AgentHandle>;
}
```

`AgentManager` should be the only owner of running agent actors. External code may hold cloned `AgentHandle` values, but it should never own or manually remove the actor task.

`spawn` starts one actor task and registers it by `agent.id()`:

```rust
let id = agent.id().to_string();
agents.insert(id.clone(), handle.clone());

tokio::spawn(async move {
    let _cleanup = scopeguard::guard(id.clone(), |id| {
        agents.remove(&id);
    });

    while let Some(command) = rx.recv().await {
        match command {
            AgentCommand::Run(request) => {
                let result = agent
                    .run_with_stop(request.input, request.stop_requested)
                    .await;
                let _ = request.reply.send(result);
            }
            AgentCommand::Stop(reply) => {
                let _ = reply.send(Ok(()));
                break;
            }
        }
    }
});
```

The exact implementation can use `scopeguard`, a small local guard type, or an equivalent RAII cleanup helper. The important rule is that any actor exit path removes the agent from the manager map.

Stopping an agent should also be handle-driven:

```rust
handle.stop().await?;
```

`stop` should signal the actor to exit. Once the actor exits, the same cleanup guard removes it from `AgentManager`; `stop` should not directly mutate the manager map from outside the actor lifecycle.

If the last handle is dropped and no actor-side keepalive is required, closing the channel may also let the actor exit naturally. That exit path should use the same cleanup guard.

The loop serializes requests by construction. This avoids history, context, and log races inside a single agent.

### Subagent-Configured AgentFactory

Subagents should use the same `AgentFactory` type as main agents. The difference should be in the runtime parameters, not in a separate factory type.

```rust
let subagent_factory = AgentFactory::create(subagent_runtime_config).await?;
```

Subagent-specific creation should be expressed by building a subagent `AgentRuntimeConfig`:

- Generate or accept subagent id.
- Create subagent private directory.
- Create subagent session store.
- Create subagent run log database.
- Configure subagent prompt, identity, and rules.
- Disable the `subagent` tool inside subagents.
- Create a child `AgentFactory` with these runtime parameters.
- Use that factory to create the child `ExecutionAgent` and `AutonomousAgent`.

This keeps `AgentManager` independent from subagent-specific details.

### Tool Registry Construction

`AgentRuntimeConfig` should not store a ready-made `ToolRegistry` for later cloning. A cloned registry clones `ToolSpec` values and their handlers, which tends to force handlers into `Arc`-shared state and limits how tool implementations can manage per-agent resources.

Prefer storing a registry builder:

```rust
pub type ToolRegistryBuilder =
    Arc<dyn Fn(ToolRegistryBuildContext) -> BoxFuture<'static, Result<ToolRegistry>> + Send + Sync>;

pub struct AgentRuntimeConfig {
    pub tool_registry_builder: Option<ToolRegistryBuilder>,
    // ...
}
```

Each agent creation should call the builder and receive a fresh `ToolRegistry`:

```rust
let registry = config
    .tool_registry_builder
    .as_ref()
    .map(|builder| builder(build_context))
    .transpose()
    .await?;
```

This keeps tool handlers free to own per-agent resources such as MCP clients, process handles, UI control sessions, or subagent tool state without accidentally sharing them across agents through `Clone`.

The builder can still choose to share explicit global resources when that is intended. The important part is that sharing becomes an explicit builder decision, not a side effect of cloning `ToolSpec`.

Fresh registry construction also makes the `subagent` tool easier to wire. The builder can create the `subagent` tool with the exact `AgentFactory` or base runtime configuration that belongs to the current agent. That is more natural than cloning a registry first and then late-binding a placeholder tool.

With a fresh registry per agent, `ToolSpec` no longer needs to be cloneable. Prefer owning handlers directly:

```rust
pub struct ToolSpec {
    pub name: String,
    pub help: String,
    pub input_schema: Value,
    pub handler: Box<dyn ToolHandler>,
    // ...
}
```

This is cleaner than `Arc<dyn ToolHandler>` for the default path because a `ToolSpec` owns its handler. If a specific handler intentionally needs shared state, that handler can own an `Arc<T>` internally. Sharing then becomes explicit and local to that tool implementation.

This also implies follow-up cleanup:

- Remove `Clone` from `ToolSpec` if it is no longer needed.
- Replace registry APIs that clone specs, such as `ToolRegistry::all()`, with consuming or borrowing APIs.
- Keep `ToolRegistry::to_rig_tools(...)` as a borrowing operation because model tool definitions do not need handler ownership.
- Make registry merge/build APIs move `ToolSpec` values instead of cloning them.

## One-Shot Subagent Flow

The current `subagent` tool should become a thin orchestration layer:

1. Parse the model-provided task.
2. Build subagent metadata from `ToolInvocationContext`.
3. Write metadata through `context.update_metadata(...)`.
4. Build a subagent-specific `AgentRuntimeConfig`.
5. Create an `AgentFactory` from that config.
6. Create the subagent `AutonomousAgent`.
7. Call `AgentManager::spawn(agent)`.
8. Call `handle.send(subagent_input(task)).await`.
9. Return the final answer plus log references.

This means one-shot subagents and future persistent agents share the same manager/handle infrastructure.

## Runtime Tool Binding

The current `AgentFactory::bound_tool_registry` should be removed.

Instead:

- `AgentFactory` should build a fresh registry for each agent through `tool_registry_builder`.
- Runtime/bootstrap or a tool-runtime builder should explicitly bind the `subagent` tool while building the registry.
- The `subagent` tool should capture `AgentManager` and the current agent's `AgentFactory` or enough base runtime configuration to build a subagent-configured `AgentFactory`.

This avoids hidden tool mutation inside `AgentFactory::create_execution_agent`.

## Data And Logs

Agent data remains database-backed:

- Main sessions use the existing session database.
- Subagents keep independent session databases.
- The subagent tool writes child log references to `tool_calls.metadata_json`.
- UI should inspect subagent logs by loading the child session database dynamically.

`AgentManager` should not expose or manipulate `RunLog` directly. Any flushing or logger cleanup belongs inside the agent/factory-created run future or the agent's own run lifecycle.

## Implementation Phases

### Phase 1: Agent Identity

- Add `id` and log references to `AutonomousAgent`.
- Add `AutonomousAgent::id()`.
- Ensure main agent and subagents have stable ids.

### Phase 2: Handle-Based Manager

- Introduce `AgentCommand` and `AgentRunRequest`.
- Refactor `AgentHandle` to hold `mpsc::Sender<AgentCommand>`.
- Refactor `AgentManager::spawn` to accept `AutonomousAgent`.
- Store handles by `agent.id()`.
- Add `AgentHandle::send`, `send_with_stop`, and `stop`.
- Add actor-exit cleanup so agents automatically unregister from the manager map.
- Do not expose `AgentManager::remove` as a public lifecycle API.

### Phase 3: Subagent Factory Configuration

- Reuse `AgentFactory` for subagents.
- Add a helper or builder for subagent-specific `AgentRuntimeConfig` if needed.
- Move subagent creation logic out of `AgentManager`.
- Remove `AgentSpawnRequest`.
- Remove manager-level knowledge of prompt, rules, session DB paths, and disabled tools.

### Phase 4: Fresh Tool Registry Builder

- Replace `AgentRuntimeConfig::tool_registry: Option<ToolRegistry>` with a registry builder.
- Build a fresh `ToolRegistry` whenever creating an `ExecutionAgent`.
- Bind runtime-specific tools such as `subagent` inside the builder.
- Remove reliance on cloning `ToolSpec` handlers as the normal registry construction path.
- Change `ToolSpec.handler` from `Arc<dyn ToolHandler>` to `Box<dyn ToolHandler>` once cloning is removed.
- Keep intentional global sharing explicit inside builder closures.

### Phase 5: Subagent Tool Migration

- Update the `subagent` tool to:
  - build a subagent-specific `AgentRuntimeConfig`;
  - create a normal `AgentFactory` with that config;
  - create a subagent `AutonomousAgent`;
  - spawn it through `AgentManager`;
  - send one input through `AgentHandle`;
  - return the matched `AgentRunResult`.
- Preserve `tool_calls.metadata_json` for child log references.

### Phase 6: Remove Bound Registry

- Remove `AgentFactory::bound_tool_registry`.
- Make `AgentFactory::create_execution_agent` use a freshly built registry.
- Bind `subagent` explicitly during runtime/tool setup.
- Ensure subagents receive a registry without the `subagent` tool.

### Phase 7: UI And Future Background Agents

- Keep the current one-shot subagent UI behavior.
- Treat the child log viewer as a dynamic view over the child database.
- Later, reuse `AgentHandle` for persistent/background agents.
- Add list/query APIs only after the handle-based core is stable.

## Open Decisions

- Whether `AgentHandle` should expose `AgentLogRef` directly.
- Whether `AgentHandle::send` should reject new input after a fatal agent error.
- Whether cancellation should be per request, per agent, or both.
- Whether persistent background agents should be persisted across app restarts.

## Recommended First Cut

Build only:

- `AutonomousAgent::id()`.
- `AgentCommand` and `AgentRunRequest`.
- `AgentHandle::send`.
- `AgentHandle::stop`.
- `AgentManager::spawn(agent)`.
- Automatic manager-map cleanup when the actor exits.
- Subagent-specific `AgentRuntimeConfig` builder/helper.
- Fresh per-agent `ToolRegistry` builder.
- Subagent tool migration to `spawn + send`.
- Removal of `AgentSpawnRequest`.
- Removal of `AgentFactory::bound_tool_registry`.

This keeps the architecture clean while preserving the existing one-shot subagent behavior.
