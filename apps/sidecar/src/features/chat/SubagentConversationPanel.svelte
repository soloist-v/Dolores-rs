<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import SvelteVirtualChat from "@humanspeak/svelte-virtual-chat";
  import type { AppTheme } from "../../app/theme";
  import type { ToolCall } from "../../api/contracts/chat";
  import { subagentInfoFromToolCall } from "./utils";
  import type { ChatItem } from "../../api/contracts/chat";
  import { SUBAGENT_CONVERSATION_PAGE_SIZE } from "../../lib/format";

  import { hydrateToolIcons } from "./utils";
  import { errorMessage } from "../../lib/format";
  import ToolInfoRow from "./ToolInfoRow.svelte";
  import EmptyState from "../shared/EmptyState.svelte";
  import { timelineItemKey } from "../../app/timelineItemKey";
  import ChatItemCard from "./ChatItemCard.svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { styleString } from "../../lib/dom";
  import { api } from "../../api/operations";

  let {
    refreshKey,
    theme,
    toolCall,
  }: {
    refreshKey: number;
    theme: AppTheme;
    toolCall: ToolCall;
  } = $props();

  let info = $derived(subagentInfoFromToolCall(toolCall));

  let timeline = $state<ChatItem[]>([]);
  const setTimeline = (update: StateUpdate<typeof timeline>) => {
    timeline = applyStateUpdate(timeline, update);
  };

  let page = $state(1);
  const setPage = (update: StateUpdate<typeof page>) => {
    page = applyStateUpdate(page, update);
  };

  let total = $state(0);
  const setTotal = (update: StateUpdate<typeof total>) => {
    total = applyStateUpdate(total, update);
  };

  let loaded = $state(false);
  const setLoaded = (update: StateUpdate<typeof loaded>) => {
    loaded = applyStateUpdate(loaded, update);
  };

  let loading = $state(false);
  const setLoading = (update: StateUpdate<typeof loading>) => {
    loading = applyStateUpdate(loading, update);
  };

  let error = $state<string | null>(null);
  const setError = (update: StateUpdate<typeof error>) => {
    error = applyStateUpdate(error, update);
  };

  let totalPages = $derived(
    Math.max(1, Math.ceil(total / SUBAGENT_CONVERSATION_PAGE_SIZE)),
  );

  async function loadTimeline(nextPage = 1) {
    if (!info.childId || !info.sessionDbPath) {
      setLoaded(true);
      setError("Subagent session information is missing.");
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const result = await api.loadSubagentTimeline({
        request: {
          childId: info.childId,
          sessionDbPath: info.sessionDbPath,
          page: nextPage,
          pageSize: SUBAGENT_CONVERSATION_PAGE_SIZE,
        },
      });
      setTimeline(await hydrateToolIcons(result.items));
      setPage(result.page);
      setTotal(result.total);
      setLoaded(true);
    } catch (caught) {
      setError(errorMessage(caught));
      setLoaded(true);
    } finally {
      setLoading(false);
    }
  }

  watch(
    () => [refreshKey],
    () => {
      if (refreshKey <= 0) {
        return;
      }
      void loadTimeline(page);
    },
  );

  watch(
    () => [info.childId, info.sessionDbPath],
    () => {
      setTimeline([]);
      setPage(1);
      setTotal(0);
      setLoaded(false);
      setError(null);
      void loadTimeline(1);
    },
  );
</script>

<div class="tool-basic-grid tool-basic-grid--fill">
  <ToolInfoRow label="Child agent" value={info.childId}></ToolInfoRow>

  <ToolInfoRow label="Session DB" value={info.sessionDbPath}></ToolInfoRow>

  <ToolInfoRow label="Conversation" value={info.conversationPath}></ToolInfoRow>

  <div class="subagent-conversation-panel">
    {#if loading && !loaded}<EmptyState text="Loading subagent conversation..."
      ></EmptyState>{:else}{#if error}<EmptyState text={error}
        ></EmptyState>{:else}{#if timeline.length > 0}
          <div class="subagent-pagination">
            <button
              type="button"
              class="subagent-page-button"
              disabled={loading || page <= 1}
              onclick={() => void loadTimeline(page - 1)}>Previous</button
            >

            <div class="subagent-page-label">
              Page
              {page}
              /
              {totalPages}
              ·
              {total}
              items
            </div>

            <button
              type="button"
              class="subagent-page-button"
              disabled={loading || page >= totalPages}
              onclick={() => void loadTimeline(page + 1)}>Next</button
            >
          </div>

          <div class="subagent-conversation-scroll">
            {#key `${info.childId}:${page}`}<SvelteVirtualChat
                messages={timeline}
                getMessageId={(item) => String(timelineItemKey(item))}
                containerClass="h-full"
                viewportClass="h-full"
                >{#snippet renderMessage(item)}<div
                    style={styleString({
                      paddingLeft: 8,
                      paddingRight: 8,
                      paddingBottom: 9,
                    })}
                  >
                    <ChatItemCard {item} {theme}></ChatItemCard>
                  </div>{/snippet}</SvelteVirtualChat
              >{/key}
          </div>
        {:else}{#if error}<EmptyState text={error}
            ></EmptyState>{:else}{#if loaded}<EmptyState
                text="No subagent conversation records"
              ></EmptyState>{:else}<EmptyState
                text="Subagent conversation has not loaded yet"
              ></EmptyState>{/if}{/if}{/if}{/if}{/if}
  </div>
</div>
