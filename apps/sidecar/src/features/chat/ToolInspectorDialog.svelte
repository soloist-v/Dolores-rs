<script lang="ts">
  import { dialogFocus, portal } from "../../lib/dom";
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ChatItem } from "../../api/contracts/chat";
  import type { ToolCall } from "../../api/contracts/chat";
  import type { AppTheme } from "../../app/theme";
  import { subagentInfoFromToolCall } from "./utils";
  import { toolSummaryLabel } from "./utils";
  import { RefreshCw } from "@lucide/svelte";
  import { X } from "@lucide/svelte";
  import EmptyState from "../shared/EmptyState.svelte";
  import SubagentConversationPanel from "./SubagentConversationPanel.svelte";
  import ToolBasicPanel from "./ToolBasicPanel.svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    error,
    item,
    loading,
    onClose,
    onRefresh,
    toolCall,
    theme,
  }: {
    error: string | null;
    item: ChatItem;
    loading: boolean;
    onClose: () => void;
    onRefresh: () => void;
    toolCall: ToolCall | null;
    theme: AppTheme;
  } = $props();

  let hasSubagentTab = $derived(
    !!toolCall &&
      ["subagent", "agent"].includes(toolCall.toolName) &&
      !!subagentInfoFromToolCall(toolCall).childId,
  );

  let activeTab = $state<"basic" | "conversation">("basic");
  const setActiveTab = (update: StateUpdate<typeof activeTab>) => {
    activeTab = applyStateUpdate(activeTab, update);
  };

  let conversationRefreshKey = $state(0);
  const setConversationRefreshKey = (
    update: StateUpdate<typeof conversationRefreshKey>,
  ) => {
    conversationRefreshKey = applyStateUpdate(conversationRefreshKey, update);
  };

  watch(
    () => [activeTab, hasSubagentTab],
    () => {
      if (!hasSubagentTab && activeTab === "conversation") {
        setActiveTab("basic");
      }
    },
  );
</script>

<div
  role="dialog"
  aria-modal="true"
  aria-label="Tool details"
  tabindex="-1"
  use:portal
  use:dialogFocus
  onkeydown={(event) => {
    if (event.key === "Escape") onClose();
  }}
  class="tool-inspector-backdrop"
  onmousedown={onClose}
>
  <div
    role="presentation"
    class="tool-inspector-dialog"
    onmousedown={(event) => event.stopPropagation()}
  >
    <div class="tool-inspector-header">
      <div class="min-w-0">
        <div class="truncate text-sm font-medium text-zinc-100">
          Tool details
        </div>

        <div class="mt-0.5 truncate text-[11px] text-zinc-500">
          {toolCall?.toolName ?? toolSummaryLabel(item.content)}
        </div>
      </div>

      <div class="flex shrink-0 items-center gap-1.5">
        <button
          type="button"
          class="tool-inspector-icon-button"
          title="Refresh"
          aria-label="Refresh"
          onclick={() => {
            if (activeTab === "conversation") {
              setConversationRefreshKey((value) => value + 1);
            } else {
              onRefresh();
            }
          }}
        >
          <RefreshCw size={14}></RefreshCw>
        </button>

        <button
          type="button"
          class="tool-inspector-icon-button"
          title="Close"
          aria-label="Close"
          onclick={onClose}
        >
          <X size={15}></X>
        </button>
      </div>
    </div>

    <div class="tool-inspector-tabs">
      <button
        type="button"
        class={activeTab === "basic" ? "is-active" : ""}
        onclick={() => setActiveTab("basic")}>Basic</button
      >

      {#if hasSubagentTab}<button
          type="button"
          class={activeTab === "conversation" ? "is-active" : ""}
          onclick={() => setActiveTab("conversation")}>Conversation</button
        >{/if}
    </div>

    <div class="tool-inspector-body">
      {#if loading}<EmptyState text="Loading tool details"
        ></EmptyState>{:else}{#if error}<EmptyState text={error}
          ></EmptyState>{:else}{#if toolCall}{#if activeTab === "conversation" && hasSubagentTab}<SubagentConversationPanel
                refreshKey={conversationRefreshKey}
                {theme}
                {toolCall}
              ></SubagentConversationPanel>{:else}<ToolBasicPanel
                {toolCall}
                {theme}
              ></ToolBasicPanel>{/if}{:else}<EmptyState
              text="Tool details are not available"
            ></EmptyState>{/if}{/if}{/if}
    </div>
  </div>
</div>
