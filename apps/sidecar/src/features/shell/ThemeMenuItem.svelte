<script lang="ts">
  import { Check } from "@lucide/svelte";
  import type { Snippet } from "svelte";

  let {
    active,
    icon,
    label,
    onSelect,
  }: {
    active: boolean;
    icon: Snippet;
    label: string;
    onSelect: () => void;
  } = $props();
</script>

<button
  type="button"
  class={active
    ? "flex w-full items-center gap-2 bg-sky-500/10 px-3 py-2 text-left text-xs text-sky-100"
    : "flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"}
  role="menuitemradio"
  aria-checked={active}
  onclick={onSelect}
>
  <span class="grid size-4 shrink-0 place-items-center">{@render icon()}</span>

  <span class="min-w-0 flex-1">{label}</span>

  {#if active}<Check size={13} aria-hidden="true"></Check>{/if}
</button>
