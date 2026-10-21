<script lang="ts">
  import { Sparkles } from "@lucide/svelte";
  import { ChevronRight } from "@lucide/svelte";
  import { ChevronDown } from "@lucide/svelte";
  import MarkdownContent from "./MarkdownContent.svelte";

  let {
    reasoning,
    open,
  }: {
    reasoning: string;
    open?: boolean;
  } = $props();
</script>

<details class="thinking-block timeline-message-thinking" {open}>
  <summary class="thinking-summary">
    <Sparkles size={13} strokeWidth={1.8} aria-hidden="true"></Sparkles>

    <span class="min-w-0 truncate">Thinking</span>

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
    <MarkdownContent value={reasoning} muted></MarkdownContent>
  </div>
</details>
