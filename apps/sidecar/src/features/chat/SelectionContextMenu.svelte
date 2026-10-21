<script lang="ts">
  import { onMount } from "svelte";
  import { Copy } from "@lucide/svelte";
  import { portal, styleString } from "../../lib/dom";
  import { copyTextToClipboard } from "../../platform/browser";

  let {
    menu,
    onClose,
  }: {
    menu: { x: number; y: number; text: string };
    onClose: () => void;
  } = $props();

  const left = $derived(Math.max(8, Math.min(menu.x, window.innerWidth - 180)));
  const top = $derived(Math.max(8, Math.min(menu.y, window.innerHeight - 56)));

  onMount(() => {
    const close = () => onClose();
    const keydown = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    window.addEventListener("mousedown", close);
    window.addEventListener("contextmenu", close, true);
    window.addEventListener("keydown", keydown);
    window.addEventListener("scroll", close, true);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("contextmenu", close, true);
      window.removeEventListener("keydown", keydown);
      window.removeEventListener("scroll", close, true);
      window.removeEventListener("resize", close);
    };
  });
</script>

<div
  use:portal
  role="menu"
  tabindex="-1"
  aria-label="Selected text actions"
  class="floating-menu-surface fixed z-[80] w-44 overflow-hidden rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
  style={styleString({ left, top })}
  onmousedown={(event) => {
    event.preventDefault();
    event.stopPropagation();
  }}
  oncontextmenu={(event) => event.preventDefault()}
>
  <button
    type="button"
    role="menuitem"
    class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
    onclick={() => {
      void copyTextToClipboard(menu.text);
      onClose();
    }}
  >
    <Copy size={14} aria-hidden="true" />
    <span>Copy</span>
  </button>
</div>
