<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ChildSessionSummary } from "../../api/contracts/sessions";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import { CHILD_SESSION_PAGE_SIZE } from "./utils";

  import { errorMessage } from "../../lib/format";
  import EmptyState from "../shared/EmptyState.svelte";
  import { GitBranch } from "@lucide/svelte";
  import { clamp } from "../../lib/format";
  import { formatDateTime } from "../../lib/format";
  import SessionStatusIcon from "./SessionStatusIcon.svelte";
  import { normalizeAgentLiveStatus } from "./utils";
  import { normalizeStatus } from "./utils";
  import { ChevronLeft } from "@lucide/svelte";
  import { ChevronRight } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { api } from "../../api/operations";

  let {
    offset,
    onOffsetChange,
    openChild,
    parent,
    refreshKey,
  }: {
    offset: number;
    onOffsetChange: (offset: number) => void;
    openChild: (child: ChildSessionSummary) => void;
    parent: SessionSummary;
    refreshKey: number;
  } = $props();

  let items = $state<ChildSessionSummary[]>([]);
  const setItems = (update: StateUpdate<typeof items>) => {
    items = applyStateUpdate(items, update);
  };

  let hasMore = $state(false);
  const setHasMore = (update: StateUpdate<typeof hasMore>) => {
    hasMore = applyStateUpdate(hasMore, update);
  };

  let loading = $state(true);
  const setLoading = (update: StateUpdate<typeof loading>) => {
    loading = applyStateUpdate(loading, update);
  };

  let error = $state<string | null>(null);
  const setError = (update: StateUpdate<typeof error>) => {
    error = applyStateUpdate(error, update);
  };

  let page = $derived(Math.floor(offset / CHILD_SESSION_PAGE_SIZE) + 1);

  watch(
    () => [offset, parent.id, refreshKey],
    () => {
      let cancelled = false;
      async function loadChildren() {
        setLoading(true);
        setError(null);
        try {
          const result = await api.listChildSessions({
            request: {
              parentId: parent.id,
              offset,
              limit: CHILD_SESSION_PAGE_SIZE,
            },
          });
          if (!cancelled) {
            setItems(result.items);
            setHasMore(result.hasMore);
          }
        } catch (caught) {
          if (!cancelled) {
            setError(errorMessage(caught));
          }
        } finally {
          if (!cancelled) {
            setLoading(false);
          }
        }
      }
      void loadChildren();
      return () => {
        cancelled = true;
      };
    },
  );
</script>

<section class="flex min-h-0 flex-1 flex-col overflow-hidden">
  <div class="min-h-0 flex-1 overflow-auto px-2 py-2">
    {#if loading && items.length === 0}<EmptyState
        text="Loading child sessions..."
      ></EmptyState>{:else}{#if error}<EmptyState text={error}
        ></EmptyState>{:else}{#if items.length > 0}<div class="space-y-2">
            {#each items as child (child.id)}<button
                type="button"
                class="w-full rounded-lg border border-zinc-800 bg-zinc-900/70 p-3 text-left hover:border-zinc-700 hover:bg-zinc-900"
                onclick={() => openChild(child)}
              >
                <div class="flex items-start gap-2">
                  <span
                    class="grid size-8 shrink-0 place-items-center rounded-lg bg-zinc-800 text-zinc-400"
                  >
                    <GitBranch size={15} aria-hidden="true"></GitBranch>
                  </span>

                  <div class="min-w-0 flex-1">
                    <div class="flex min-w-0 items-center gap-2">
                      <span class="truncate text-sm font-medium text-zinc-100">
                        {child.title}
                      </span>

                      <span
                        class="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] uppercase text-zinc-400"
                      >
                        {child.agentKind}
                      </span>
                    </div>

                    <div
                      class="mt-1 line-clamp-2 text-xs leading-5 text-zinc-500"
                    >
                      {child.preview ||
                        child.currentModelId ||
                        "No conversation preview"}
                    </div>

                    <div class="mt-1 text-[10px] text-zinc-600">
                      {formatDateTime(child.updatedAt)}

                      {#if child.currentModelId}{` · ${child.currentModelId}`}{:else}{""}{/if}
                    </div>
                  </div>

                  <SessionStatusIcon
                    agentLiveStatus={normalizeAgentLiveStatus(
                      child.agentLiveStatus,
                    )}
                    status={normalizeStatus(child.status)}
                  ></SessionStatusIcon>
                </div>
              </button>{/each}
          </div>{:else}<EmptyState text="No child sessions"
          ></EmptyState>{/if}{/if}{/if}
  </div>

  <div
    class="flex shrink-0 items-center justify-center gap-3 border-t border-zinc-800 px-3 py-2"
  >
    <button
      type="button"
      class="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
      disabled={loading || offset <= 0}
      title="Previous page"
      aria-label="Previous page"
      onclick={() =>
        onOffsetChange(Math.max(0, offset - CHILD_SESSION_PAGE_SIZE))}
    >
      <ChevronLeft size={14} aria-hidden="true"></ChevronLeft>
    </button>

    <span class="min-w-14 text-center text-[11px] text-zinc-500"
      >Page
      {page}</span
    >

    <button
      type="button"
      class="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
      disabled={loading || !hasMore}
      title="Next page"
      aria-label="Next page"
      onclick={() => onOffsetChange(offset + CHILD_SESSION_PAGE_SIZE)}
    >
      <ChevronRight size={14} aria-hidden="true"></ChevronRight>
    </button>
  </div>
</section>
