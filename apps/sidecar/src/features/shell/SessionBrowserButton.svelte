<script lang="ts">
  import { Globe, LoaderCircle, X } from "@lucide/svelte";
  import { tick } from "svelte";
  import { api } from "../../api/operations";
  import { subscribe } from "../../api/client";
  import {
    DATA_CHANGED_EVENT,
    CONNECTION_RESTORED_EVENT,
  } from "../../api/events";
  import type { DataChangedNotification } from "../../api/contracts/events";
  import type { SessionBrowserState } from "../../api/contracts/browser";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    sessionId,
    onError,
  }: { sessionId: string; onError: (error: string) => void } = $props();
  let browserState = $state<SessionBrowserState | null>(null);
  let busy = $state(false);
  let loading = $state(true);
  let menuOpen = $state(false);
  let container: HTMLDivElement;
  let trigger: HTMLButtonElement;
  let firstItem = $state<HTMLButtonElement>();
  let refresh = () => Promise.resolve();
  const title = $derived(
    browserState?.available === false
      ? "Browser unavailable on this server"
      : browserState?.open
        ? `Show session browser (${browserState.pageCount} pages)`
        : "Open session browser",
  );

  watch(
    () => sessionId,
    () => {
      const id = sessionId;
      let disposed = false;
      let revision = 0;
      browserState = null;
      menuOpen = false;
      busy = false;
      loading = true;
      const reload = async () => {
        const ticket = ++revision;
        try {
          const next = await api.getSessionBrowser({ sessionId: id });
          if (!disposed && ticket === revision) browserState = next;
        } catch (error) {
          if (!disposed && ticket === revision) onError(String(error));
        } finally {
          if (!disposed && ticket === revision) loading = false;
        }
      };
      refresh = reload;
      const subscriptions = [
        subscribe<DataChangedNotification>(
          DATA_CHANGED_EVENT,
          ({ payload }) => {
            if (
              payload.entityKind === "browser" &&
              (!payload.sessionId ||
                payload.sessionId === id ||
                payload.sessionId === browserState?.rootSessionId)
            )
              void reload();
          },
        ),
        subscribe(CONNECTION_RESTORED_EVENT, () => void reload()),
      ];
      // Subscribe before the first query, just like other server-backed state.
      void Promise.all(subscriptions)
        .then(() => {
          if (!disposed) void reload();
        })
        .catch((error) => {
          if (!disposed) {
            loading = false;
            onError(String(error));
          }
        });
      const visible = () => {
        if (document.visibilityState === "visible") void reload();
      };
      document.addEventListener("visibilitychange", visible);
      return () => {
        disposed = true;
        document.removeEventListener("visibilitychange", visible);
        for (const subscription of subscriptions)
          void subscription.then((dispose) => dispose()).catch(() => {});
      };
    },
  );
  async function run(action: "show" | "close") {
    const id = sessionId;
    menuOpen = false;
    busy = true;
    try {
      if (action === "close") await api.closeSessionBrowser({ sessionId: id });
      else await api.showSessionBrowser({ sessionId: id });
    } catch (error) {
      if (id === sessionId) onError(String(error));
    } finally {
      if (id === sessionId) {
        busy = false;
        void refresh();
      }
    }
  }
  async function openMenu(event: MouseEvent) {
    event.preventDefault();
    event.stopPropagation();
    menuOpen = true;
    await tick();
    firstItem?.focus();
  }
</script>

<svelte:window
  onmousedown={(event) => {
    if (!container?.contains(event.target as Node)) menuOpen = false;
  }}
  onblur={() => {
    menuOpen = false;
  }}
  onkeydown={(event) => {
    if (!menuOpen) return;
    if (event.key === "Escape") {
      event.preventDefault();
      menuOpen = false;
      trigger?.focus();
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const items = [
        ...container.querySelectorAll<HTMLButtonElement>(
          '[role="menuitem"]:not(:disabled)',
        ),
      ];
      const index = items.indexOf(document.activeElement as HTMLButtonElement);
      items[
        (index + (event.key === "ArrowDown" ? 1 : -1) + items.length) %
          items.length
      ]?.focus();
    }
  }}
/>
<div bind:this={container} class="relative shrink-0">
  <button
    bind:this={trigger}
    type="button"
    class={`session-browser-button grid size-7 shrink-0 place-items-center rounded border border-zinc-700 hover:bg-zinc-800 disabled:opacity-60 ${browserState?.open ? "text-blue-500" : "text-zinc-500"}`}
    data-browser-open={browserState?.open ?? false}
    aria-label={title}
    {title}
    aria-busy={busy || loading}
    aria-haspopup="menu"
    aria-expanded={menuOpen}
    disabled={busy || loading || browserState?.available === false}
    onclick={() => void run("show")}
    oncontextmenu={(event) => void openMenu(event)}
  >
    {#if busy}<LoaderCircle size={15} class="animate-spin" aria-hidden="true" />
    {:else}<Globe size={15} aria-hidden="true" />{/if}
  </button>
  {#if menuOpen}
    <div
      class="floating-menu-surface absolute right-0 top-full z-50 mt-1 w-44 rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
      role="menu"
      aria-label="Session browser"
      tabindex="-1"
    >
      <button
        bind:this={firstItem}
        type="button"
        role="menuitem"
        class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:opacity-50"
        disabled={busy || loading || browserState?.available === false}
        onclick={() => void run("show")}
        ><Globe size={14} aria-hidden="true" />Show browser</button
      >
      <button
        type="button"
        role="menuitem"
        class="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:opacity-50"
        disabled={busy || !browserState?.open}
        onclick={() => void run("close")}
        ><X size={14} aria-hidden="true" />Close browser</button
      >
    </div>
  {/if}
</div>
