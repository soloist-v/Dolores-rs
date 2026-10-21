<script lang="ts">
  import type { Snippet } from "svelte";
  import type { MouseEventFor } from "../../lib/dom";

  let {
    children,
    danger = false,
    label,
    onClick,
  }: {
    children: Snippet;
    danger?: boolean;
    label: string;
    onClick: (event: MouseEventFor<HTMLButtonElement>) => void;
  } = $props();
</script>

<button
  type="button"
  class={danger
    ? "grid h-full w-10 place-items-center text-sm text-zinc-300 hover:bg-rose-600 hover:text-white"
    : "grid h-full w-10 place-items-center text-sm text-zinc-300 hover:bg-zinc-800 hover:text-white"}
  aria-label={label}
  title={label}
  onmousedown={(event) => event.stopPropagation()}
  ondblclick={(event) => event.stopPropagation()}
  onclick={onClick}
>
  {@render children?.()}
</button>
