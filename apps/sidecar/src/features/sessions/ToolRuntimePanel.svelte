<script lang="ts">
  import { api } from "../../api/operations";
  import { subscribe } from "../../api/client";
  import {
    DATA_CHANGED_EVENT,
    CONNECTION_RESTORED_EVENT,
  } from "../../api/events";
  import type { DataChangedNotification } from "../../api/contracts/events";
  import type { ToolRuntimeState } from "../../api/contracts/runtime";
  import { errorMessage } from "../../lib/format";

  let { sessionId }: { sessionId: string } = $props();
  let runtimeState = $state<ToolRuntimeState | null>(null);
  let error = $state<string | null>(null);
  $effect(() => {
    const id = sessionId;
    let disposed = false;
    let pending = false;
    let subscribed = false;
    let again = false;
    const listeners: (() => void)[] = [];
    runtimeState = null;
    error = null;
    async function refresh() {
      if (!subscribed || pending) {
        again = true;
        return;
      }
      pending = true;
      try {
        do {
          again = false;
          const next = await api.getToolRuntimeState({ sessionId: id });
          if (disposed) return;
          // One in-flight query; an invalidation during it forces another query.
          if (
            !runtimeState ||
            !next ||
            next.runtime.runtime_id !== runtimeState.runtime.runtime_id ||
            next.runtime.revision >= runtimeState.runtime.revision
          )
            runtimeState = next;
          error = null;
        } while (again && !disposed);
      } catch (caught) {
        if (!disposed) error = errorMessage(caught);
      } finally {
        pending = false;
      }
    }
    async function start() {
      try {
        const results = await Promise.allSettled([
          subscribe<DataChangedNotification>(
            DATA_CHANGED_EVENT,
            ({ payload }) => {
              if (
                payload.entityKind === "tool_runtime" &&
                (!payload.sessionId ||
                  payload.sessionId === id ||
                  payload.entityId?.startsWith(
                    runtimeState?.runtime.runtime_id ?? "unbound:",
                  ))
              )
                void refresh();
            },
          ),
          subscribe(CONNECTION_RESTORED_EVENT, () => void refresh()),
        ]);
        const ready = results.flatMap((result) =>
          result.status === "fulfilled" ? [result.value] : [],
        );
        const failed = results.find((result) => result.status === "rejected");
        if (disposed || failed) {
          ready.forEach((stop) => stop());
          if (failed?.status === "rejected") throw failed.reason;
          return;
        }
        listeners.push(...ready);
        subscribed = true;
        await refresh();
      } catch (caught) {
        if (!disposed) error = errorMessage(caught);
      }
    }
    void start();
    return () => {
      disposed = true;
      listeners.forEach((stop) => stop());
    };
  });
</script>

<section class="space-y-2 rounded border border-zinc-500/25 px-3 py-2 text-xs">
  <div class="font-medium">
    Tool runtime {#if runtimeState}<span class="text-zinc-500"
        >· {runtimeState.runtime.phase}</span
      >{/if}
  </div>
  {#if error}<p class="text-rose-500">{error}</p>
  {:else if !runtimeState}<p class="text-zinc-500">No active runtime.</p>
  {:else}
    <p class="text-zinc-500">
      {runtimeState.tools.length} visible tools · {runtimeState.runtime.active
        .length} active operations
    </p>
    {#each runtimeState.runtime.resources as resource (resource.id)}
      <div class="flex justify-between gap-2">
        <span>{resource.id}</span><span
          >{resource.phase} · generation {resource.generation} · {resource.leases}
          leases</span
        >
      </div>
      {#if resource.error}<p class="text-rose-500">{resource.error}</p>{/if}
    {/each}
    {#if runtimeState.runtime.shutdown && !runtimeState.runtime.shutdown.complete}
      <p class="text-amber-500">
        Shutdown incomplete: {runtimeState.runtime.shutdown.errors.join("; ")}
      </p>
    {/if}
    <details>
      <summary class="cursor-pointer">Visible capabilities</summary>
      <ul class="mt-2 space-y-1">
        {#each runtimeState.tools as tool (tool.name)}<li>
            {tool.name}
            <span class="text-zinc-500"
              >· {tool.execution}{tool.unavailable
                ? ` · ${tool.unavailable}`
                : ""}</span
            >
          </li>{/each}
      </ul>
    </details>
  {/if}
</section>
