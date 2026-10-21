<script lang="ts">
  import type { Snippet } from "svelte";

  let { icon, label }: { icon: Snippet; label: string } = $props();
</script>

<div class="user-attachment-card" title={label}>
  {@render icon()}

  <span class="min-w-0 flex-1 truncate text-left">{label}</span>
</div>
