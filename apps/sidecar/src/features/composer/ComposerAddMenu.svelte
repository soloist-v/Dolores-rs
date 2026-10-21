<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ComposerMentionOption } from "../../api/contracts/composer";
  import { Plus } from "@lucide/svelte";
  import ComposerContextOptionIcon from "./ComposerContextOptionIcon.svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    options,
    onSelect,
  }: {
    options: ComposerMentionOption[];
    onSelect: (option: ComposerMentionOption) => void;
  } = $props();

  let openMenu = $state(false);
  const setOpenMenu = (update: StateUpdate<typeof openMenu>) => {
    openMenu = applyStateUpdate(openMenu, update);
  };

  let menuRef: { current: HTMLDivElement | null } = { current: null };

  watch(
    () => [openMenu],
    () => {
      if (!openMenu) {
        return;
      }
      function closeMenu(event: MouseEvent) {
        if (!menuRef.current?.contains(event.target as Node)) {
          setOpenMenu(false);
        }
      }
      window.addEventListener("mousedown", closeMenu);
      return () => window.removeEventListener("mousedown", closeMenu);
    },
  );
</script>

<div bind:this={menuRef.current} class="relative">
  <button
    type="button"
    class="grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100"
    title="Add"
    aria-label="Add"
    onclick={() => setOpenMenu((value) => !value)}
  >
    <Plus size={16} aria-hidden="true"></Plus>
  </button>

  {#if openMenu}<div
      class="floating-menu-surface composer-add-menu absolute bottom-9 left-0 z-20 w-72 overflow-hidden rounded-lg border border-zinc-700 bg-zinc-950 p-1.5 shadow-xl"
    >
      <div
        class="px-2 pb-1 pt-0.5 text-[10px] uppercase tracking-wide text-zinc-500"
      >
        Add context
      </div>

      {#each options as option (option.id)}<button
          type="button"
          class="flex w-full items-center gap-2 rounded-md px-2 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"
          onclick={() => {
            setOpenMenu(false);
            onSelect(option);
          }}
        >
          <ComposerContextOptionIcon {option}></ComposerContextOptionIcon>

          <span class="min-w-0 flex-1">
            <span class="block truncate font-medium">{option.label}</span>

            <span class="mt-0.5 block truncate text-[10px] text-zinc-500">
              {option.detail}
            </span>
          </span>
        </button>{/each}
    </div>{/if}
</div>
