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

<div class="rounded border border-zinc-800 p-2">
  <div class="mb-2 text-xs font-medium text-zinc-100">{title}</div>

  <div class="space-y-2">{@render children?.()}</div>
</div>
