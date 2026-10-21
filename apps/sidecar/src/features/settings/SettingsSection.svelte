<script lang="ts">
  import type { Snippet } from "svelte";

  let {
    children,
    subtitle,
    title,
  }: {
    children: Snippet;
    subtitle?: string;
    title: string;
  } = $props();
</script>

<section class="settings-group">
  <h2 class="sr-only">{title}</h2>

  {#if subtitle}<header class="settings-group-header">
      <p class="settings-section-subtitle" title={subtitle}>{subtitle}</p>
    </header>{/if}

  <div class="settings-panel">{@render children?.()}</div>
</section>
