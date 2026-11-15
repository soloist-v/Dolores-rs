<script lang="ts">
  import InputDocumentView from "./InputDocumentView.svelte";
  import type { UserDocument } from "../../api/contracts/inputDocument";
  import type { ChatItem } from "../../api/contracts/chat";
  import { userContentPartsFromMetadata } from "./utils";
  import UserContentPartView from "./UserContentPartView.svelte";

  let { item }: { item: ChatItem } = $props();

  let parts = $derived(userContentPartsFromMetadata(item.metadata));
</script>

{#if item.metadata?.input_document}<InputDocumentView
    document={item.metadata.input_document as UserDocument}
    sessionId={item.sessionId}
  />{:else if !parts}<pre
    class="timeline-user-pre whitespace-pre-wrap break-words text-xs leading-5">
{item.content || "(无内容)"}
</pre>{:else}<div class="user-content-parts">
    {#each parts as part, index (`${item.id}-${index}`)}<UserContentPartView
        {part}
      ></UserContentPartView>{/each}
  </div>{/if}
