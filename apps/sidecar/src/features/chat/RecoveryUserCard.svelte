<script lang="ts">
  import type { ChatItem } from "../../api/contracts/chat";
  import { RefreshCw } from "@lucide/svelte";
  import UserMessageContent from "./UserMessageContent.svelte";

  let { item }: { item: ChatItem } = $props();
</script>

<details class="timeline-recovery-card">
  <summary class="timeline-recovery-summary">
    <RefreshCw size={13} strokeWidth={2.1} aria-hidden="true"></RefreshCw>

    <span>Context recovered &mdash; continuing task</span>
  </summary>

  <div class="timeline-recovery-body">
    <UserMessageContent {item}></UserMessageContent>
  </div>
</details>
