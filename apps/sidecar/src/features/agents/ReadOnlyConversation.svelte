<script lang="ts">
  import { watch } from "../../lib/reactivity.svelte";
  import type { AppTheme } from "../../app/theme";
  import { createConversationState } from "./conversationState.svelte";
  import ConversationTimeline from "../chat/ConversationTimeline.svelte";
  let {
    sessionId,
    theme,
    refreshKey = 0,
  }: { sessionId: string; theme: AppTheme; refreshKey?: number } = $props();
  const conversation = createConversationState(() => sessionId);
  watch(
    () => refreshKey,
    () => conversation.refresh(),
  );
</script>

<section
  class="agent-conversation flex min-h-0 flex-1 flex-col overflow-hidden"
  aria-label="Agent conversation"
>
  {#if conversation.error}
    <div role="status" class="shrink-0 border-b border-zinc-500/20 p-2 text-xs">
      {conversation.error}
      <button type="button" class="underline" onclick={conversation.refresh}
        >Retry conversation</button
      >
    </div>
  {/if}
  <ConversationTimeline
    {sessionId}
    {theme}
    timeline={conversation.timeline}
    streamPreview={conversation.preview}
    runFailure={conversation.failure}
    loading={conversation.loading}
    loadingOlder={conversation.loadingOlder}
    hasOlder={conversation.hasOlder}
    olderError={conversation.olderError}
    firstItemIndex={conversation.firstItemIndex}
    loadOlder={conversation.loadOlder}
  />
</section>
