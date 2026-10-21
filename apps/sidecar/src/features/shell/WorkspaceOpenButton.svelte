<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { WorkspaceOpenersSettings } from "../../api/contracts/settings";
  import WorkspaceOpenerIcon from "../settings/WorkspaceOpenerIcon.svelte";
  import { ChevronDown } from "@lucide/svelte";
  import { Check } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    onOpen,
    openers,
  }: {
    onOpen: (openerId: string) => void;
    openers: WorkspaceOpenersSettings;
  } = $props();

  let menuOpen = $state(false);
  const setMenuOpen = (update: StateUpdate<typeof menuOpen>) => {
    menuOpen = applyStateUpdate(menuOpen, update);
  };

  let menuRef: { current: HTMLDivElement | null } = { current: null };

  let enabledOpeners = $derived(openers.items.filter((item) => item.enabled));

  let defaultOpener = $derived(
    enabledOpeners.find((item) => item.id === openers.defaultId) ??
      enabledOpeners[0],
  );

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
          setMenuOpen(false);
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
</script>

{#if !defaultOpener}{:else}<div
    bind:this={menuRef.current}
    class="relative flex h-7 shrink-0"
  >
    <button
      type="button"
      class="grid w-7 place-items-center rounded-l border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
      title={`Open workspace with ${defaultOpener.label}`}
      aria-label={`Open workspace with ${defaultOpener.label}`}
      onclick={() => onOpen(defaultOpener.id)}
    >
      <WorkspaceOpenerIcon icon={defaultOpener.icon} size={14}
      ></WorkspaceOpenerIcon>
    </button>

    <button
      type="button"
      class="grid w-5 place-items-center rounded-r border border-l-0 border-zinc-700 text-zinc-400 hover:bg-zinc-800 hover:text-zinc-200"
      title="Choose how to open workspace"
      aria-label="Choose how to open workspace"
      aria-haspopup="menu"
      aria-expanded={menuOpen}
      onclick={() => setMenuOpen((current) => !current)}
    >
      <ChevronDown size={11} aria-hidden="true"></ChevronDown>
    </button>

    {#if menuOpen}<div
        class="absolute right-0 top-full z-50 mt-1 max-h-72 w-44 overflow-y-auto rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
        role="menu"
        tabindex="-1"
        aria-label="Open workspace with"
      >
        {#each enabledOpeners as opener (opener.id)}<button
            type="button"
            class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"
            role="menuitem"
            onclick={() => {
              setMenuOpen(false);
              onOpen(opener.id);
            }}
          >
            <span class="grid size-4 shrink-0 place-items-center">
              <WorkspaceOpenerIcon icon={opener.icon} size={14}
              ></WorkspaceOpenerIcon>
            </span>

            <span class="min-w-0 flex-1 truncate">{opener.label}</span>

            {#if opener.id === defaultOpener.id}<Check
                size={13}
                class="text-sky-300"
                aria-hidden="true"
              ></Check>{/if}
          </button>{/each}
      </div>{/if}
  </div>{/if}
