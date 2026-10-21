<script lang="ts">
  import { isDesktop } from "../../platform/desktop";
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import type { WorkspaceOpenersSettings } from "../../api/contracts/settings";
  import { PanelRightOpen } from "@lucide/svelte";
  import WorkspaceOpenerIcon from "../settings/WorkspaceOpenerIcon.svelte";
  import { Check } from "@lucide/svelte";
  import { FolderOpen } from "@lucide/svelte";
  import { ChevronRight } from "@lucide/svelte";
  import { SlidersHorizontal } from "@lucide/svelte";
  import { CircleStop } from "@lucide/svelte";
  import { Edit3 } from "@lucide/svelte";
  import { Trash2 } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { styleString } from "../../lib/dom";

  let {
    menu,
    openInNewWindow,
    openers,
    openWorkspaceWith,
    requestDelete,
    requestRename,
    requestManagement,
    requestStop,
    stoppingSessionId,
  }: {
    menu: { x: number; y: number; session: SessionSummary };
    openInNewWindow: (session: SessionSummary) => void;
    openers: WorkspaceOpenersSettings;
    openWorkspaceWith: (session: SessionSummary, openerId: string) => void;
    requestDelete: (session: SessionSummary) => void;
    requestRename: (session: SessionSummary) => void;
    requestManagement: (session: SessionSummary) => void;
    requestStop: (session: SessionSummary) => void;
    stoppingSessionId: string | null;
  } = $props();

  let enabledOpeners = $derived(openers.items.filter((item) => item.enabled));

  let defaultOpener = $derived(
    enabledOpeners.find((opener) => opener.id === openers.defaultId) ??
      enabledOpeners[0] ??
      null,
  );

  let alternateOpeners = $derived(
    enabledOpeners.filter((opener) => opener.id !== defaultOpener?.id),
  );

  let openWithMenuOpen = $state(false);
  const setOpenWithMenuOpen = (
    update: StateUpdate<typeof openWithMenuOpen>,
  ) => {
    openWithMenuOpen = applyStateUpdate(openWithMenuOpen, update);
  };

  const menuWidth = 208;

  let menuLeft = $derived(
    Math.max(8, Math.min(menu.x, window.innerWidth - menuWidth - 8)),
  );

  let canStopAgent = $derived(menu.session.agentLiveStatus === "alive");

  let mainItemCount = $derived(
    1 +
      (defaultOpener ? 1 : 0) +
      (alternateOpeners.length > 0 ? 1 : 0) +
      3 +
      (canStopAgent ? 1 : 0),
  );

  let mainMenuHeight = $derived(mainItemCount * 36 + 18);

  let submenuTopOffset = $derived(36 + (defaultOpener ? 36 : 0));

  let submenuHeight = $derived(alternateOpeners.length * 36 + 8);

  let requiredHeight = $derived(
    Math.max(mainMenuHeight, submenuTopOffset + submenuHeight),
  );

  let menuTop = $derived(
    Math.max(
      8,
      Math.min(
        menu.y,
        window.innerHeight -
          Math.min(window.innerHeight - 16, requiredHeight) -
          8,
      ),
    ),
  );

  let submenuSpaceLeft = $derived(menuLeft - 8);

  let submenuSpaceRight = $derived(
    window.innerWidth - (menuLeft + menuWidth) - 8,
  );

  let submenuOverlaysMain = $derived(
    Math.max(submenuSpaceLeft, submenuSpaceRight) < menuWidth + 4,
  );

  let submenuOpensLeft = $derived(
    !submenuOverlaysMain && submenuSpaceLeft > submenuSpaceRight,
  );

  let hasWorkspace = $derived(menu.session.workspace.trim().length > 0);

  watch(
    () => [menu.session.id, menu.x, menu.y],
    () => {
      setOpenWithMenuOpen(false);
    },
  );
</script>

<div
  class="floating-menu-surface fixed z-50 w-52 overflow-visible rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
  style={styleString({ left: menuLeft, top: menuTop })}
  role="menu"
  tabindex="-1"
  aria-label="Session actions"
  onmousedown={(event) => event.stopPropagation()}
  oncontextmenu={(event) => event.preventDefault()}
>
  {#if isDesktop}<button
      type="button"
      class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
      role="menuitem"
      onclick={() => openInNewWindow(menu.session)}
    >
      <PanelRightOpen size={14} aria-hidden="true"></PanelRightOpen>

      <span>Open in new window</span>
    </button>{/if}

  {#if isDesktop && defaultOpener}<button
      type="button"
      class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:text-zinc-600"
      role="menuitem"
      disabled={!hasWorkspace}
      onclick={() => openWorkspaceWith(menu.session, defaultOpener.id)}
    >
      <WorkspaceOpenerIcon icon={defaultOpener.icon} size={14}
      ></WorkspaceOpenerIcon>

      <span class="min-w-0 flex-1 truncate"
        >Open with
        {defaultOpener.label}</span
      >

      <Check size={13} class="text-sky-300" aria-hidden="true"></Check>
    </button>{/if}

  {#if isDesktop && alternateOpeners.length > 0}<div
      role="presentation"
      class="relative"
      onmouseenter={() => setOpenWithMenuOpen(true)}
      onmouseleave={() => setOpenWithMenuOpen(false)}
    >
      <button
        type="button"
        class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:text-zinc-600"
        role="menuitem"
        aria-haspopup="menu"
        aria-expanded={openWithMenuOpen}
        disabled={!hasWorkspace}
        onfocus={() => setOpenWithMenuOpen(true)}
        onclick={() => setOpenWithMenuOpen(true)}
      >
        <FolderOpen size={14} aria-hidden="true"></FolderOpen>

        <span class="min-w-0 flex-1 truncate">Open with</span>

        <ChevronRight size={13} aria-hidden="true"></ChevronRight>
      </button>

      {#if openWithMenuOpen}<div
          class={`floating-menu-surface absolute top-0 z-[51] max-h-[calc(100vh-16px)] w-52 overflow-y-auto rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl ${submenuOverlaysMain ? "left-0" : submenuOpensLeft ? "right-full mr-1" : "left-full ml-1"}`}
          style={styleString(
            submenuOverlaysMain ? { top: -submenuTopOffset } : undefined,
          )}
          role="menu"
          tabindex="-1"
          aria-label="Open session workspace with"
        >
          {#each alternateOpeners as opener (opener.id)}<button
              type="button"
              class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
              role="menuitem"
              onclick={() => openWorkspaceWith(menu.session, opener.id)}
            >
              <WorkspaceOpenerIcon icon={opener.icon} size={14}
              ></WorkspaceOpenerIcon>

              <span class="min-w-0 flex-1 truncate">{opener.label}</span>
            </button>{/each}
        </div>{/if}
    </div>{/if}

  <button
    type="button"
    class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
    role="menuitem"
    onclick={() => requestManagement(menu.session)}
  >
    <SlidersHorizontal size={14} aria-hidden="true"></SlidersHorizontal>

    <span>Session management</span>
  </button>

  {#if canStopAgent}<button
      type="button"
      class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:cursor-wait disabled:text-zinc-600"
      role="menuitem"
      disabled={stoppingSessionId === menu.session.id}
      onclick={() => requestStop(menu.session)}
    >
      <CircleStop size={14} aria-hidden="true"></CircleStop>

      <span>
        {#if stoppingSessionId === menu.session.id}{"Stopping agent..."}{:else}{"Stop agent"}{/if}
      </span>
    </button>{/if}

  <button
    type="button"
    class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
    role="menuitem"
    onclick={() => requestRename(menu.session)}
  >
    <Edit3 size={14} aria-hidden="true"></Edit3>

    <span>Rename</span>
  </button>

  <div class="my-1 border-t border-zinc-800"></div>

  <button
    type="button"
    class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-rose-200 hover:bg-rose-500/10"
    role="menuitem"
    onclick={() => requestDelete(menu.session)}
  >
    <Trash2 size={14} aria-hidden="true"></Trash2>

    <span>Delete session</span>
  </button>
</div>
