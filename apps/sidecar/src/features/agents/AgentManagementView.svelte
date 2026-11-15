<script lang="ts">
  import {
    ChevronLeft,
    ChevronRight,
    RefreshCw,
    ArrowLeft,
  } from "@lucide/svelte";
  import type { AppTheme } from "../../app/theme";
  import type { AgentOverviewState } from "./overviewState.svelte";
  import { treeRows } from "./presentation";
  import AgentStatus from "./AgentStatus.svelte";
  import ReadOnlyConversation from "./ReadOnlyConversation.svelte";
  let { state, theme }: { state: AgentOverviewState; theme: AppTheme } =
    $props();
  const selected = $derived(
    state.data?.selected?.agent.id === state.selectedId
      ? state.data.selected
      : null,
  );
</script>

<section
  class="agent-management flex min-h-0 flex-1 flex-col"
  aria-label="Background agents"
>
  <div
    class="flex shrink-0 flex-wrap items-center gap-2 border-b border-zinc-500/20 p-2 text-xs"
  >
    <input
      class="min-w-0 flex-1 rounded border border-zinc-500/30 bg-transparent px-2 py-1"
      aria-label="Search agents"
      placeholder="Search session, agent or ID"
      value={state.query}
      oninput={(e) => (state.query = e.currentTarget.value)}
    />
    <label class="flex items-center gap-1"
      ><input
        type="checkbox"
        checked={state.activeOnly}
        onchange={(e) => (state.activeOnly = e.currentTarget.checked)}
      />Active tasks</label
    >
    <button
      type="button"
      class="rounded border border-zinc-500/30 p-1"
      title="Refresh agents"
      aria-label="Refresh agents"
      onclick={() => state.refresh()}
      disabled={state.loading}><RefreshCw size={14} /></button
    >
    {#if state.data}<div class="w-full opacity-60" aria-label="Agent counts">
        {state.data.counts.running} running · {state.data.counts.waiting} waiting
        · {state.data.counts.idle} idle · {state.data.counts.closed} closed
      </div>{/if}
  </div>
  {#if state.error}<div role="status" class="shrink-0 p-2 text-xs">
      {state.error}
      <button type="button" class="underline" onclick={() => state.refresh()}
        >Retry agents</button
      >
    </div>{/if}
  <div
    class="grid min-h-0 flex-1 grid-cols-1 min-[760px]:grid-cols-[minmax(240px,34%)_minmax(0,1fr)]"
  >
    <section
      class={`${state.selectedId ? "hidden min-[760px]:flex" : "flex"} min-h-0 flex-col border-r border-zinc-500/20`}
      aria-label="Agent sessions"
    >
      <div class="min-h-0 flex-1 overflow-auto p-2">
        {#if !state.data && !state.error}<p class="p-3 text-xs opacity-60">
            Loading agents…
          </p>
        {:else if state.data?.groups.length === 0}<p
            class="p-3 text-xs opacity-60"
          >
            {state.activeOnly ? "No active tasks" : "No matching agents"}
          </p>
        {:else}{#each state.data?.groups ?? [] as group (group.sessionId)}
            <section
              class="mb-3"
              aria-label={`Agents in ${group.title || group.sessionId}`}
            >
              <h2
                class="mb-1 truncate px-1 text-xs font-medium"
                title={group.sessionId}
              >
                {group.title || group.sessionId}
              </h2>
              {#each treeRows(group.agents) as row (row.entry.agent.id)}
                <button
                  type="button"
                  class="agent-entry mb-1 block w-full rounded border border-zinc-500/20 px-2 py-2 text-left text-xs hover:border-zinc-500/60"
                  style:padding-left={`${8 + Math.min(row.depth, 8) * 12}px`}
                  aria-pressed={state.selectedId === row.entry.agent.id}
                  onclick={() => (state.selectedId = row.entry.agent.id)}
                  title={row.entry.agent.id}
                >
                  <span class="flex flex-wrap justify-between gap-1"
                    ><span class="font-medium"
                      >{row.depth ? "↳ " : ""}{row.entry.agent.title ||
                        row.entry.agent.id}</span
                    ><AgentStatus entry={row.entry} /></span
                  >
                  {#if row.entry.agent.task}<span
                      class="mt-1 line-clamp-2 block opacity-60"
                      >{row.entry.agent.task.summary ||
                        "Image or resource task"}{row.entry.agent.task.truncated
                        ? "…"
                        : ""}</span
                    >{/if}
                  <span
                    class="mt-1 block truncate font-mono text-[10px] opacity-40"
                    >{row.entry.agent.id}</span
                  >
                  {#if row.entry.error}<span class="mt-1 block opacity-60"
                      >Conversation unavailable</span
                    >{/if}
                </button>
              {/each}
            </section>
          {/each}{/if}
      </div>
      <div
        class="flex shrink-0 items-center justify-center gap-3 border-t border-zinc-500/20 p-2 text-xs"
      >
        <button
          type="button"
          aria-label="Previous agent sessions"
          disabled={state.loading || state.offset === 0}
          onclick={() => (state.offset -= 20)}><ChevronLeft size={16} /></button
        >
        <span
          >Page {Math.floor(state.offset / 20) + 1} · {state.data
            ?.totalGroups ?? 0} sessions</span
        >
        <button
          type="button"
          aria-label="Next agent sessions"
          disabled={state.loading || !state.data?.hasMore}
          onclick={() => (state.offset += 20)}
          ><ChevronRight size={16} /></button
        >
      </div>
    </section>
    <section
      class={`${state.selectedId ? "flex" : "hidden min-[760px]:flex"} min-h-0 flex-col overflow-hidden`}
      aria-label="Selected agent"
    >
      {#if state.selectedId}
        <div class="shrink-0 border-b border-zinc-500/20 p-2 text-xs">
          <button
            type="button"
            class="mb-1 flex items-center gap-1 opacity-70"
            onclick={() => (state.selectedId = null)}
            ><ArrowLeft size={13} />Back to agent list</button
          >
          <div class="flex flex-wrap justify-between gap-1">
            <strong>{selected?.agent.title || state.selectedId}</strong
            >{#if selected}<AgentStatus entry={selected} />{/if}
          </div>
          {#if selected?.agent.task}<p class="mt-1 break-words opacity-60">
              {selected.agent.task.summary}{selected.agent.task.truncated
                ? "…"
                : ""}
            </p>{/if}
          <div class="mt-1 break-all font-mono text-[10px] opacity-40">
            {state.selectedId} · Read only
          </div>
        </div>
        {#key state.selectedId}<ReadOnlyConversation
            sessionId={state.selectedId}
            {theme}
          />{/key}
      {:else}<p class="m-auto p-4 text-center text-xs opacity-60">
          Select an agent to follow its conversation
        </p>{/if}
    </section>
  </div>
</section>

<style>
  .agent-entry[aria-pressed="true"] {
    border-color: var(--agent-plan-active, #10b981);
    background: color-mix(in srgb, currentColor 5%, transparent);
  }
</style>
