<script lang="ts">
  import { untrack } from "svelte";
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import SvelteVirtualChat from "@humanspeak/svelte-virtual-chat";
  import type { ChildSessionSummary } from "../../api/contracts/sessions";
  import type { AppTheme } from "../../app/theme";
  import type { ChatItem } from "../../api/contracts/chat";

  import { SUBAGENT_CONVERSATION_PAGE_SIZE } from "../../lib/format";
  import { hydrateToolIcons } from "./utils";
  import { errorMessage } from "../../lib/format";
  import { ChevronLeft } from "@lucide/svelte";
  import { ChevronRight } from "@lucide/svelte";
  import EmptyState from "../shared/EmptyState.svelte";
  import { timelineItemKey } from "../../app/timelineItemKey";
  import ChatItemCard from "./ChatItemCard.svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { styleString } from "../../lib/dom";
  import { api } from "../../api/operations";

  let {
    child,
    refreshKey,
    theme,
  }: {
    child: ChildSessionSummary;
    refreshKey: number;
    theme: AppTheme;
  } = $props();

  let timeline = $state<ChatItem[]>([]);
  const setTimeline = (update: StateUpdate<typeof timeline>) => {
    timeline = applyStateUpdate(timeline, update);
  };

  let page = $state(1);
  const setPage = (update: StateUpdate<typeof page>) => {
    page = applyStateUpdate(page, update);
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

  let lastRefreshKeyRef = { current: untrack(() => refreshKey) };

  async function loadTimeline(nextPage: number) {
    setLoading(true);
    setError(null);
    try {
      const result = await api.loadSubagentTimeline({
        request: {
          childId: child.id,
          sessionDbPath: "",
          page: nextPage,
          pageSize: SUBAGENT_CONVERSATION_PAGE_SIZE,
        },
      });
      setTimeline(await hydrateToolIcons(result.items));
      setPage(result.page);
      setHasMore(result.hasMore);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setLoading(false);
    }
  }

  watch(
    () => [child.id],
    () => {
      setTimeline([]);
      setPage(1);
      setHasMore(false);
      void loadTimeline(1);
    },
  );

  watch(
    () => [refreshKey],
    () => {
      if (refreshKey === lastRefreshKeyRef.current) {
        return;
      }
      lastRefreshKeyRef.current = refreshKey;
      void loadTimeline(page);
    },
  );
</script>

<section class="flex min-h-0 flex-1 flex-col overflow-hidden">
  <div
    class="flex shrink-0 items-center justify-center gap-3 border-b border-zinc-800 px-3 py-2"
  >
    <button
      type="button"
      class="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
      disabled={loading || page <= 1}
      title="Previous timeline page"
      aria-label="Previous timeline page"
      onclick={() => void loadTimeline(page - 1)}
    >
      <ChevronLeft size={14} aria-hidden="true"></ChevronLeft>
    </button>

    <span class="min-w-20 text-center text-[11px] text-zinc-500"
      >Page
      {page}
      · Read only</span
    >

    <button
      type="button"
      class="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
      disabled={loading || !hasMore}
      title="Next timeline page"
      aria-label="Next timeline page"
      onclick={() => void loadTimeline(page + 1)}
    >
      <ChevronRight size={14} aria-hidden="true"></ChevronRight>
    </button>
  </div>

  <div class="relative min-h-0 flex-1">
    {#if loading && timeline.length === 0}<EmptyState
        text="Loading child timeline..."
      ></EmptyState>{:else}{#if error}<EmptyState text={error}
        ></EmptyState>{:else}{#if timeline.length > 0}{#key `${child.id}:${page}`}<SvelteVirtualChat
              messages={timeline}
              getMessageId={(item) => String(timelineItemKey(item))}
              containerClass="h-full"
              viewportClass="h-full"
              >{#snippet renderMessage(item)}<div
                  style={styleString({
                    paddingLeft: 8,
                    paddingRight: 8,
                    paddingBottom: 8,
                  })}
                >
                  <ChatItemCard {item} {theme}></ChatItemCard>
                </div>{/snippet}</SvelteVirtualChat
            >{/key}{:else}<EmptyState text="No child conversation records"
          ></EmptyState>{/if}{/if}{/if}

    {#if loading && timeline.length > 0}<div
        class="timeline-page-loader timeline-page-loader-overlay"
      >
        Refreshing...
      </div>{/if}
  </div>
</section>
