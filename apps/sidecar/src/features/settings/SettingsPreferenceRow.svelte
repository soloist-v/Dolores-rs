<script lang="ts">
  import type { Snippet } from "svelte";

  let {
    children,
    description,
    title,
  }: {
    children: Snippet;
    description: string;
    title: string;
  } = $props();
</script>

<div class="settings-preference-row">
  <div class="settings-preference-copy">
    <div class="settings-preference-title">{title}</div>

    <div class="settings-preference-description">{description}</div>
  </div>

  <div class="settings-preference-control">{@render children?.()}</div>
</div>
