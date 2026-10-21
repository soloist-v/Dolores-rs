<script lang="ts">
  import { LoaderCircle } from "@lucide/svelte";

  let { loading = false, text }: { loading?: boolean; text: string } = $props();
</script>

<div class="flex min-h-9 items-center gap-2 px-3 text-[11px] text-zinc-600">
  {#if loading}<LoaderCircle size={12} class="animate-spin" aria-hidden="true"
    ></LoaderCircle>{/if}

  <span class="truncate">{text}</span>
</div>
