<script lang="ts">
  import type { Snippet } from "svelte";

  let {
    children,
    disabled = false,
    label,
    onClick,
  }: {
    children: Snippet;
    disabled?: boolean;
    label: string;
    onClick: () => void;
  } = $props();
</script>

<button
  type="button"
  class="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-50"
  {disabled}
  title={label}
  aria-label={label}
  onclick={(event) => {
    event.stopPropagation();
    onClick();
  }}
>
  {@render children?.()}
</button>
