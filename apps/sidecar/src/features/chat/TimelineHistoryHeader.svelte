<script lang="ts">
  import type { TimelineHistoryContext } from "../../api/contracts/chat";

  let { context }: { context: TimelineHistoryContext } = $props();
</script>

<div class="timeline-history-header" aria-live="polite">
  {#if context.loadingOlder}<span>Loading previous messages...</span
    >{:else}{#if context.olderError}<button
        type="button"
        onclick={context.onRetry}>Retry loading previous messages</button
      >{:else}{#if !context.hasOlder}<span>Beginning of conversation</span
        >{/if}{/if}{/if}
</div>
