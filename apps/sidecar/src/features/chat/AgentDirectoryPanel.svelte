<script lang="ts">
  import { subscribe } from "../../api/client";
  import { api } from "../../api/operations";
  import {
    DATA_CHANGED_EVENT,
    CONNECTION_RESTORED_EVENT,
  } from "../../api/events";
  import type { DataChangedNotification } from "../../api/contracts/events";
  import type { AgentDirectory } from "../../api/contracts/agents";
  import type { AppTheme } from "../../app/theme";
  import SubagentConversationPanel from "./SubagentConversationPanel.svelte";

  let { sessionId, theme }: { sessionId: string; theme: AppTheme } = $props();
  function activityLabel(activity: string) {
    return (
      (
        {
          calling_model: "responding",
          executing_tools: "using tools",
          awaiting_input: "waiting for input",
          awaiting_messages: "waiting for messages",
          joining_children: "waiting for agents",
          recovering: "recovering context",
          draining: "finishing",
        } as Record<string, string>
      )[activity] ?? activity.replaceAll("_", " ")
    );
  }
  let directory = $state<AgentDirectory | null>(null);
  let error = $state<string | null>(null);
  let selected = $state<string | null>(null);
  let refreshVersion = $state(0);

  $effect(() => {
    const id = sessionId;
    let disposed = false;
    let loading = false;
    let dirty = false;
    const stops: Array<() => void> = [];
    directory = null;
    selected = null;
    error = null;
    async function refresh() {
      if (loading || disposed) {
        dirty = true;
        return;
      }
      loading = true;
      do {
        dirty = false;
        try {
          const result = await api.agentDirectory({ sessionId: id });
          if (!disposed) {
            directory = result;
            refreshVersion++;
            error = null;
          }
        } catch (caught) {
          if (!disposed) error = String(caught);
        }
      } while (dirty && !disposed);
      loading = false;
    }
    // Subscribe before the initial query. The shared transport connects the
    // websocket before delivering either subscriptions or requests.
    void (async () => {
      try {
        const stop = await subscribe<DataChangedNotification>(
          DATA_CHANGED_EVENT,
          ({ payload }) => {
            if (
              payload.entityKind === "agent_directory" ||
              (payload.entityKind === "agent_activity" &&
                (payload.sessionId === id ||
                  directory?.agents.some(
                    (agent) => agent.id === payload.sessionId,
                  ))) ||
              (payload.entityKind === "timeline" &&
                (payload.sessionId === id ||
                  directory?.agents.some(
                    (agent) => agent.id === payload.sessionId,
                  )))
            )
              void refresh();
          },
        );
        if (disposed) {
          stop();
          return;
        }
        stops.push(stop);
        const reconnect = await subscribe(
          CONNECTION_RESTORED_EVENT,
          () => void refresh(),
        );
        if (disposed) {
          reconnect();
          return;
        }
        stops.push(reconnect);
        await refresh();
      } catch (caught) {
        if (!disposed) error = String(caught);
      }
    })();
    return () => {
      disposed = true;
      stops.forEach((stop) => stop());
    };
  });
</script>

{#if directory && directory.agents.length > 1}
  <details
    class="shrink-0 border-b border-zinc-500/20 px-3 py-1 text-xs"
    aria-label="Agent task tree"
  >
    <summary class="cursor-pointer select-none opacity-70"
      >Agents · {directory.agents.length}</summary
    >
    <div class="max-h-52 overflow-auto py-1">
      {#each directory.agents as agent (agent.id)}
        <button
          type="button"
          class="mb-1 block w-full rounded border border-zinc-500/20 p-2 text-left"
          title={agent.id}
          onclick={() => (selected = selected === agent.id ? null : agent.id)}
          disabled={!agent.parent_id}
        >
          <span class="flex justify-between gap-2"
            ><span>{agent.parent_id ? "↳ " : ""}{agent.title || agent.id}</span
            ><span class="opacity-60">{activityLabel(agent.activity)}</span
            ></span
          >
          {#if agent.task}<span class="mt-1 block break-words opacity-60"
              >{agent.task.summary}{agent.task.truncated ? "…" : ""}</span
            >{/if}
          <span class="block break-all text-[10px] opacity-40">{agent.id}</span>
        </button>
      {/each}
    </div>
    {#if selected}<div class="h-80 min-h-0 overflow-hidden">
        <SubagentConversationPanel
          agentId={selected}
          refreshKey={refreshVersion}
          {theme}
        />
      </div>{/if}
    {#if error}<p role="status">{error}</p>{/if}
  </details>
{/if}
