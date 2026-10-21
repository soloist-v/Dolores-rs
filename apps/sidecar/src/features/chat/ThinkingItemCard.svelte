<script lang="ts">
  import type { ChatItem } from "../../api/contracts/chat";
  import { Sparkles } from "@lucide/svelte";
  import { ChevronRight } from "@lucide/svelte";
  import { ChevronDown } from "@lucide/svelte";
  import MarkdownContent from "./MarkdownContent.svelte";

  let {
    item,
    open,
  }: {
    item: ChatItem;
    open: boolean;
  } = $props();

  let visibleStatus = $derived(
    item.status && item.status !== "complete" ? item.status : null,
  );
</script>

<details class="thinking-block" {open}>
  <summary class="thinking-summary">
    <Sparkles size={13} strokeWidth={1.8} aria-hidden="true"></Sparkles>

    <span class="min-w-0 truncate">Thinking</span>

    {#if visibleStatus}<span class="timeline-status">{visibleStatus}</span>{/if}

    <ChevronRight
      size={13}
      strokeWidth={2}
      class="thinking-chevron thinking-chevron-collapsed"
      aria-hidden="true"
    ></ChevronRight>

    <ChevronDown
      size={13}
      strokeWidth={2}
      class="thinking-chevron thinking-chevron-expanded"
      aria-hidden="true"
    ></ChevronDown>
  </summary>

  <div class="thinking-content">
    <MarkdownContent value={item.content || "Empty thinking"} muted
    ></MarkdownContent>
  </div>
</details>
