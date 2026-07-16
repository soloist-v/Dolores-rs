# Parallel Tool Calls Plan

## Summary

Dolores should execute multiple tool calls from the same model response as one batch. Tool calls in a batch are run concurrently up to a configured maximum concurrency. After all calls in the model response finish, Dolores appends tool results and synthetic user messages to context in the original model output order.

This keeps the execution rule simple:

- If the model emits multiple tool calls in one response, Dolores may run them concurrently.
- If the model needs strict ordering, it should emit one tool call, observe the result, then continue in a later turn.
- Dolores should not infer dependencies from tool names or arguments in the first version.

The main goal is to make future one-shot sub-agent tools practical: the main Agent can dispatch several independent specialist tasks in one response, Dolores can run them in parallel, and the next model turn can synthesize the returned results.

## Goals

- Run same-turn tool calls concurrently instead of sequentially.
- Preserve deterministic conversation order for tool results.
- Keep tool execution semantics easy for the model to understand.
- Avoid tool-specific scheduling rules in the first version.
- Add a bounded maximum concurrency to prevent resource spikes.
- Prepare the execution layer for future one-shot sub-agent tools.

## Non-Goals

- No long-lived sub-agent manager in this phase.
- No bidirectional main-agent/sub-agent conversation in this phase.
- No dependency graph planner for tool calls.
- No per-tool conflict detection for files, terminals, keyboard, mouse, or UI state.
- No special serialization for `computer_use`, `pfs`, or file-writing tools in the first version.

## Execution Semantics

When a model response contains tool calls:

1. Preserve the original `tool_calls` order.
2. Split them into batches of size `max_parallel_tool_calls`.
3. Run all calls inside each batch concurrently.
4. Wait for the whole batch to finish before starting the next batch.
5. After all batches finish, append all tool results to `AgentContext` and `conversation.jsonl` in the original `tool_calls` order.
6. Collect synthetic user messages from all tool results.
7. Append synthetic user messages after all tool results, also in original tool call order.
8. Start the next model request only after the entire batch processing step is complete.

Errors are ordinary tool results. One failed tool call should not cancel other tool calls in the same batch.

## Model Contract

Add stable system prompt guidance similar to:

```text
When you emit multiple tool calls in the same response, Dolores may execute them concurrently. If actions depend on each other or affect shared state such as keyboard, mouse, terminal input, files, or UI state, call tools one at a time and observe results before continuing.
```

This shifts ordering responsibility to the model. It also makes `computer_use` behavior explicit: if UI actions must be sequential, the model should issue one action per turn and observe the screen before the next action.

## Configuration

Current config already has:

```rust
parallel_tool_calls: Option<bool>
```

This controls the provider/model request parameter. It does not currently make Dolores execute tools concurrently.

Add a Dolores-local execution limit:

```yaml
agent:
  parallel_tool_calls: true
  max_parallel_tool_calls: 4
```

Recommended defaults:

- `parallel_tool_calls`: keep current behavior if unset for provider request parameters.
- `max_parallel_tool_calls`: default to `4`.
- Clamp to a safe range, for example `1..=16`.
- If set to `1`, execution is effectively sequential but still uses the same batch code path.

The local execution limit should apply regardless of whether the provider supports the `parallel_tool_calls` request parameter. Some providers may return multiple tool calls even without this flag.

## Implementation Plan

### 1. Config

- Add `max_parallel_tool_calls: Option<usize>` to `AgentConfig`.
- Pass it through `AgentFactory` into `ExecutionAgentServices`.
- Store it on `ExecutionAgent`.
- Normalize with a helper:

```rust
fn effective_max_parallel_tool_calls(value: Option<usize>) -> usize {
    value.unwrap_or(4).clamp(1, 16)
}
```

### 2. Execution Loop

Replace the sequential execution block in `ExecutionAgent::run_with_stop`:

```rust
for tc in &tool_calls {
    let execution = self.execute_tool_call(tc, &run_id).await;
    ...
}
```

with a helper:

```rust
async fn execute_tool_call_batches(
    &self,
    tool_calls: &[ToolCall],
    run_id: &str,
) -> Vec<ToolExecution>
```

Behavior:

- Iterate `tool_calls.chunks(max_parallel_tool_calls)`.
- For each chunk, run calls concurrently.
- Return `Vec<ToolExecution>` in the original order.

Use `futures_util::future::join_all` for the first implementation. The tool count per batch is bounded, so `join_all` is simple and sufficient.

### 3. Final Processing

After `execute_tool_call_batches` returns:

- Iterate over ordered executions and matching `tool_calls`.
- Add `ToolResult` messages to context.
- Persist `ToolResult` messages to `conversation.jsonl`.
- Collect synthetic user messages from executions.
- Append synthetic user messages after every tool result has been persisted.

This preserves the existing history shape while removing per-tool blocking.

### 4. Logging

Keep `execute_tool_call` responsible for:

- `tool_start`
- `tool_result`
- unknown-tool handling
- error-to-result conversion

Because tools finish out of order, log order may differ from conversation order. This is acceptable because every log payload includes `tool_call_id` and `tool_name`.

Optionally add batch-level run events:

- `tool_batch_start`
- `tool_batch_end`

These are useful for debugging but not required for the first cut.

### 5. Tests

Add focused unit/integration tests around `ExecutionAgent` or a small helper if constructing the full agent is heavy.

Required tests:

- Multiple slow tools complete in roughly one batch duration, not the sum of durations.
- Results are appended in original tool call order even when later calls finish first.
- A failed tool call does not prevent other calls from returning.
- `max_parallel_tool_calls = 1` keeps sequential behavior.
- `max_parallel_tool_calls = 2` with 5 calls runs in 3 batches.
- Synthetic user messages are appended after all tool results and preserve original tool call order.

## Future Sub-Agent Phase

After parallel tool execution lands, add a one-shot sub-agent tool rather than a long-lived manager:

```json
{
  "task": "Inspect the skills index implementation for race conditions.",
  "context": "Relevant files are under crates/dolores-core/src/tools/skills.",
  "label": "skills-index-review"
}
```

The tool runs a temporary isolated Agent and returns a structured result. The main Agent can emit multiple such calls in one response, and Dolores will execute them concurrently through the batch executor.

Recommended first-cut constraints:

- Sub-agent is one-shot and ends after producing a result.
- No child sub-agents.
- No live conversation between main Agent and sub-agent.
- Inherit workspace, enabled tools, and model profile.
- Do not inherit full main history by default; receive only explicit task/context.
- Store logs under the parent session, for example:

```text
<session_dir>/subagents/0/
<session_dir>/subagents/1/
```

Numeric ids can still be used for logs/results, but the first tool can synchronously return the result instead of requiring `spawn/read/status`.

## Risks

- The model may accidentally issue concurrent calls that mutate shared state.
- Concurrent file edits can conflict.
- Concurrent `pfs send` calls to the same process can interleave input.
- Concurrent `computer_use` calls can race keyboard and mouse state.

The first version accepts this risk and makes the rule explicit in the prompt. If this becomes painful, add a later `ToolConcurrency` policy:

```rust
enum ToolConcurrency {
    Parallel,
    Serialized,
    Exclusive,
}
```

That policy should be a later refinement, not a blocker for the initial implementation.

## Recommended First Cut

Build only:

- `max_parallel_tool_calls` config.
- Batch executor in `ExecutionAgent`.
- Ordered final result processing.
- System prompt guidance.
- Tests for timing, ordering, errors, batching, and synthetic messages.

Do not build sub-agents until the tool execution layer has this behavior.
