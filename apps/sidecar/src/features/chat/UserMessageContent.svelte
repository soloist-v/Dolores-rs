<script lang="ts">
  import type { ChatItem } from "../../api/contracts/chat";
  import { userContentPartsFromMetadata } from "./utils";
  import UserContentPartView from "./UserContentPartView.svelte";

  let { item }: { item: ChatItem } = $props();

  let parts = $derived(userContentPartsFromMetadata(item.metadata));
</script>

{#if !parts}<pre
    class="timeline-user-pre whitespace-pre-wrap break-words text-xs leading-5">
{item.content || "(无内容)"}
</pre>{:else}<div class="user-content-parts">
    {#each parts as part, index (`${item.id}-${index}`)}<UserContentPartView
        {part}
      ></UserContentPartView>{/each}
  </div>{/if}
