<script lang="ts">
  import { Copy } from "@lucide/svelte";
  import { styleString } from "../../lib/dom";

  let {
    menu,
    canCopyImage,
    copyImage,
  }: {
    menu: { x: number; y: number };
    canCopyImage: boolean;
    copyImage: () => void;
  } = $props();

  let left = $derived(Math.min(menu.x, window.innerWidth - 180));

  let top = $derived(Math.min(menu.y, window.innerHeight - 56));
</script>

<div
  role="presentation"
  class="floating-menu-surface fixed z-50 w-44 overflow-hidden rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
  style={styleString({ left: Math.max(8, left), top: Math.max(8, top) })}
  onmousedown={(event) => event.stopPropagation()}
  oncontextmenu={(event) => event.preventDefault()}
>
  <button
    type="button"
    class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:text-zinc-600"
    disabled={!canCopyImage}
    onclick={copyImage}
  >
    <Copy size={14} aria-hidden="true"></Copy>

    <span>Copy image</span>
  </button>
</div>
