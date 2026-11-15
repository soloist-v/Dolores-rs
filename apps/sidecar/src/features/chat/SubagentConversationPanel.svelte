<script lang="ts">
  import type { AppTheme } from "../../app/theme";
  import type { ToolCall } from "../../api/contracts/chat";
  import { subagentInfoFromToolCall } from "./utils";
  import ReadOnlyConversation from "../agents/ReadOnlyConversation.svelte";
  import EmptyState from "../shared/EmptyState.svelte";
  let {
    refreshKey,
    theme,
    toolCall,
    agentId,
  }: {
    refreshKey: number;
    theme: AppTheme;
    toolCall?: ToolCall;
    agentId?: string;
  } = $props();
  const childId = $derived(
    agentId ?? (toolCall ? subagentInfoFromToolCall(toolCall).childId : ""),
  );
</script>

<div class="flex h-full min-h-0 flex-col">
  {#if childId}<ReadOnlyConversation sessionId={childId} {theme} {refreshKey} />
  {:else}<EmptyState text="Subagent session information is missing." />{/if}
</div>
