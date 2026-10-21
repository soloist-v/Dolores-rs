<script lang="ts">
  import type { Snippet } from "svelte";

  let {
    children,
    title,
  }: {
    children: Snippet;
    title: string;
  } = $props();
</script>

<section
  class="desktop-settings-group"
  aria-labelledby={`desktop-settings-${title.toLowerCase()}`}
>
  <h2
    id={`desktop-settings-${title.toLowerCase()}`}
    class="desktop-settings-group-title"
  >
    {title}
  </h2>

  <div class="settings-panel">{@render children?.()}</div>
</section>
