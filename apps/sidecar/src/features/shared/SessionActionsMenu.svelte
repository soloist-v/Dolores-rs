<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import { ArrowDown } from "@lucide/svelte";
  import { List } from "@lucide/svelte";
  import { SlidersHorizontal } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    onOpenManagement,
  }: {
    onOpenManagement: () => void;
  } = $props();

  let menuOpen = $state(false);
  const setMenuOpen = (update: StateUpdate<typeof menuOpen>) => {
    menuOpen = applyStateUpdate(menuOpen, update);
  };

  let menuRef: { current: HTMLDivElement | null } = { current: null };

  let triggerRef: { current: HTMLButtonElement | null } = { current: null };

  let managementItemRef: { current: HTMLButtonElement | null } = {
    current: null,
  };

  watch(
    () => [menuOpen],
    () => {
      if (!menuOpen) {
        return;
      }
      function closeMenu(event: MouseEvent) {
        if (!menuRef.current?.contains(event.target as Node)) {
          setMenuOpen(false);
        }
      }
      function closeMenuOnEscape(event: globalThis.KeyboardEvent) {
        if (event.key === "Escape") {
          event.preventDefault();
          setMenuOpen(false);
          window.requestAnimationFrame(() => triggerRef.current?.focus());
        }
      }
      window.addEventListener("mousedown", closeMenu);
      window.addEventListener("keydown", closeMenuOnEscape);
      return () => {
        window.removeEventListener("mousedown", closeMenu);
        window.removeEventListener("keydown", closeMenuOnEscape);
      };
    },
  );

  watch(
    () => [menuOpen],
    () => {
      if (menuOpen) {
        managementItemRef.current?.focus();
      }
    },
  );
</script>

<div
  bind:this={menuRef.current}
  class="relative flex h-7 shrink-0 max-[239px]:hidden"
>
  <button
    bind:this={triggerRef.current}
    type="button"
    class="grid w-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 hover:text-zinc-100"
    title="Session actions"
    aria-label="Session actions"
    aria-haspopup="menu"
    aria-expanded={menuOpen}
    onclick={() => setMenuOpen((current) => !current)}
    onkeydown={(event) => {
      if (event.key === "ArrowDown") {
        event.preventDefault();
        setMenuOpen(true);
      }
    }}
  >
    <List size={15} aria-hidden="true"></List>
  </button>

  {#if menuOpen}<div
      class="floating-menu-surface absolute right-0 top-full z-50 mt-1 w-48 overflow-hidden rounded border border-zinc-700 py-1 shadow-xl"
      role="menu"
      tabindex="-1"
      aria-label="Session actions"
    >
      <div class="px-3 py-1 text-[10px] text-zinc-500" role="presentation">
        Session
      </div>

      <button
        bind:this={managementItemRef.current}
        type="button"
        class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
        role="menuitem"
        onclick={() => {
          setMenuOpen(false);
          onOpenManagement();
        }}
      >
        <SlidersHorizontal size={14} aria-hidden="true"></SlidersHorizontal>

        <span>Session management</span>
      </button>
    </div>{/if}
</div>
