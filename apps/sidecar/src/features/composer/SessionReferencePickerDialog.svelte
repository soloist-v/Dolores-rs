<script lang="ts">
  import { focusElement } from "../../lib/dom";
  import { dialogFocus } from "../../lib/dom";
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SessionReferenceRow } from "../../api/contracts/composer";
  import type { SessionReferencePage } from "../../api/contracts/composer";
  import { errorMessage } from "../../lib/format";

  import { movePickerActiveIndex } from "./utils";
  import { MessageSquare } from "@lucide/svelte";
  import { X } from "@lucide/svelte";
  import EmptyState from "../shared/EmptyState.svelte";
  import { formatDateTime } from "../../lib/format";
  import { ArrowLeft } from "@lucide/svelte";
  import { ChevronRight } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { elementRef } from "../../lib/dom";
  import type { KeyboardEventFor } from "../../lib/dom";
  import { api } from "../../api/operations";

  let {
    excludeSessionIds,
    onCancel,
    onSelect,
  }: {
    excludeSessionIds: string[];
    onCancel: () => void;
    onSelect: (session: SessionReferenceRow) => void;
  } = $props();

  let query = $state("");
  const setQuery = (update: StateUpdate<typeof query>) => {
    query = applyStateUpdate(query, update);
  };

  let offset = $state(0);
  const setOffset = (update: StateUpdate<typeof offset>) => {
    offset = applyStateUpdate(offset, update);
  };

  let page = $state<SessionReferencePage | null>(null);
  const setPage = (update: StateUpdate<typeof page>) => {
    page = applyStateUpdate(page, update);
  };

  let loading = $state(true);
  const setLoading = (update: StateUpdate<typeof loading>) => {
    loading = applyStateUpdate(loading, update);
  };

  let loadError = $state("");
  const setLoadError = (update: StateUpdate<typeof loadError>) => {
    loadError = applyStateUpdate(loadError, update);
  };

  let activeSessionIndex = $state(0);
  const setActiveSessionIndex = (
    update: StateUpdate<typeof activeSessionIndex>,
  ) => {
    activeSessionIndex = applyStateUpdate(activeSessionIndex, update);
  };

  let sessionOptionRefs: { current: Record<string, HTMLButtonElement | null> } =
    { current: {} };

  let excludeKey = $derived(excludeSessionIds.join("\n"));

  watch(
    () => [excludeKey, offset, query],
    () => {
      let cancelled = false;
      const timeout = window.setTimeout(
        () => {
          setLoading(true);
          setLoadError("");
          void api
            .listSessionReferences({
              request: {
                query,
                offset,
                limit: 20,
                excludeSessionIds,
              },
            })
            .then((result) => {
              if (!cancelled) {
                setPage(result);
                setActiveSessionIndex(0);
              }
            })
            .catch((caught) => {
              if (!cancelled) {
                setLoadError(errorMessage(caught));
              }
            })
            .finally(() => {
              if (!cancelled) {
                setLoading(false);
              }
            });
        },
        query ? 220 : 0,
      );
      return () => {
        cancelled = true;
        window.clearTimeout(timeout);
      };
    },
  );

  watch(
    () => [onCancel],
    () => {
      function closeOnEscape(event: globalThis.KeyboardEvent) {
        if (event.key === "Escape") {
          onCancel();
        }
      }
      window.addEventListener("keydown", closeOnEscape);
      return () => window.removeEventListener("keydown", closeOnEscape);
    },
  );

  watch(
    () => [activeSessionIndex, page],
    () => {
      const activeSession = page?.items[activeSessionIndex];
      if (activeSession) {
        sessionOptionRefs.current[activeSession.id]?.scrollIntoView({
          block: "nearest",
        });
      }
    },
  );

  function handleSessionSearchKeyDown(
    event: KeyboardEventFor<HTMLInputElement>,
  ) {
    const items = page?.items ?? [];
    if (event.isComposing || loading || loadError || items.length === 0) {
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const direction = event.key === "ArrowDown" ? 1 : -1;
      setActiveSessionIndex((current) =>
        movePickerActiveIndex(current, items.length, direction),
      );
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      onSelect(items[Math.min(activeSessionIndex, items.length - 1)]);
    }
  }

  function showSessionPage(nextOffset: number) {
    setPage(null);
    setLoading(true);
    setActiveSessionIndex(0);
    setOffset(Math.max(0, nextOffset));
  }
</script>

<div
  class="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-labelledby="session-reference-picker-title"
  onmousedown={onCancel}
>
  <div
    role="presentation"
    class="startup-progress-dialog flex h-[min(78vh,38rem)] w-full max-w-xl flex-col overflow-hidden rounded-xl border shadow-2xl"
    onmousedown={(event) => event.stopPropagation()}
  >
    <div class="flex items-center gap-3 border-b border-zinc-800 px-4 py-3">
      <span
        class="grid size-9 shrink-0 place-items-center rounded-lg bg-zinc-900 text-zinc-400"
      >
        <MessageSquare size={16} aria-hidden="true"></MessageSquare>
      </span>

      <div class="min-w-0 flex-1">
        <div
          id="session-reference-picker-title"
          class="text-sm font-medium text-zinc-100"
        >
          Reference a session
        </div>

        <div class="mt-0.5 text-[11px] text-zinc-500">
          Search previous sessions and add one as historical context.
        </div>
      </div>

      <button
        type="button"
        class="grid size-8 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200"
        title="Close"
        aria-label="Close"
        onclick={onCancel}
      >
        <X size={14} aria-hidden="true"></X>
      </button>
    </div>

    <div class="border-b border-zinc-800 p-3">
      <input
        use:focusElement
        class="h-9 w-full rounded-lg border border-zinc-800 bg-zinc-950 px-3 text-xs text-zinc-300 outline-none focus:border-sky-500"
        placeholder="Search title, workspace, or session ID"
        value={query}
        role="combobox"
        aria-autocomplete="list"
        aria-expanded={!loading && !loadError}
        aria-controls="session-reference-results"
        aria-activedescendant={page?.items[activeSessionIndex]
          ? `session-reference-option-${page.items[activeSessionIndex].id}`
          : undefined}
        oninput={(event) => {
          setQuery(event.currentTarget.value);
          setOffset(0);
          setPage(null);
          setLoading(true);
          setActiveSessionIndex(0);
        }}
        onkeydown={handleSessionSearchKeyDown}
      />
    </div>

    <div
      id="session-reference-results"
      class="min-h-0 flex-1 overflow-y-auto p-2"
      role="listbox"
      tabindex="-1"
      aria-label="Sessions"
    >
      {#if loading}<EmptyState text="Loading sessions..."
        ></EmptyState>{:else}{#if loadError}<EmptyState text={loadError}
          ></EmptyState>{:else}{#if page?.items.length}<div class="space-y-1">
              {#each page.items as session, index (session.id)}<button
                  id={`session-reference-option-${session.id}`}
                  use:elementRef={(element) => {
                    sessionOptionRefs.current[session.id] = element;
                  }}
                  type="button"
                  class={index === activeSessionIndex
                    ? "flex w-full items-center gap-3 rounded-lg bg-sky-500/10 px-3 py-2.5 text-left text-sky-100"
                    : "flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-left hover:bg-zinc-800"}
                  role="option"
                  aria-selected={index === activeSessionIndex}
                  onmouseenter={() => setActiveSessionIndex(index)}
                  onclick={() => onSelect(session)}
                >
                  <span
                    class="grid size-8 shrink-0 place-items-center rounded-lg bg-zinc-900 text-zinc-400"
                  >
                    <MessageSquare size={14} aria-hidden="true"></MessageSquare>
                  </span>

                  <span class="min-w-0 flex-1">
                    <span
                      class="block truncate text-xs font-medium text-zinc-200"
                    >
                      {session.title || session.id}
                    </span>

                    <span
                      class="mt-0.5 block truncate text-[10px] text-zinc-500"
                    >
                      {session.workspace || session.id}
                    </span>
                  </span>

                  <span class="shrink-0 text-[10px] text-zinc-500">
                    {formatDateTime(session.updatedAt)}
                  </span>
                </button>{/each}
            </div>{:else}<EmptyState
              text={query ? "No matching sessions" : "No sessions available"}
            ></EmptyState>{/if}{/if}{/if}
    </div>

    <div class="flex items-center gap-2 border-t border-zinc-800 px-4 py-3">
      <span class="text-[11px] text-zinc-500"
        >Page
        {Math.floor(offset / 20) + 1}
      </span>

      <div class="min-w-0 flex-1"></div>

      <button
        type="button"
        class="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
        title="Previous page"
        aria-label="Previous page"
        disabled={loading || offset === 0}
        onclick={() => showSessionPage(offset - 20)}
      >
        <ArrowLeft size={14} aria-hidden="true"></ArrowLeft>
      </button>

      <button
        type="button"
        class="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
        title="Next page"
        aria-label="Next page"
        disabled={loading || !page?.hasMore}
        onclick={() => showSessionPage(offset + 20)}
      >
        <ChevronRight size={14} aria-hidden="true"></ChevronRight>
      </button>
    </div>
  </div>
</div>
