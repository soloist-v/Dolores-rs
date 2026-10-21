<script lang="ts">
  import { dialogFocus } from "../../lib/dom";
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ReferenceDirectoryPage } from "../../api/contracts/composer";
  import { errorMessage } from "../../lib/format";
  import { FolderOpen } from "@lucide/svelte";
  import { File } from "@lucide/svelte";
  import { X } from "@lucide/svelte";
  import { ArrowLeft } from "@lucide/svelte";
  import { RefreshCw } from "@lucide/svelte";
  import EmptyState from "../shared/EmptyState.svelte";
  import { formatFileSize } from "./utils";
  import { ChevronRight } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { api } from "../../api/operations";

  let {
    initialPath,
    mode,
    onCancel,
    onSelect,
  }: {
    initialPath: string;
    mode: "file" | "directory";
    onCancel: () => void;
    onSelect: (paths: string[]) => void;
  } = $props();

  let path = $state<string | null>(untrack(() => initialPath.trim() || null));
  const setPath = (update: StateUpdate<typeof path>) => {
    path = applyStateUpdate(path, update);
  };

  let offset = $state(0);
  const setOffset = (update: StateUpdate<typeof offset>) => {
    offset = applyStateUpdate(offset, update);
  };

  let page = $state<ReferenceDirectoryPage | null>(null);
  const setPage = (update: StateUpdate<typeof page>) => {
    page = applyStateUpdate(page, update);
  };

  let selected = $state<Set<string>>(new Set());
  const setSelected = (update: StateUpdate<typeof selected>) => {
    selected = applyStateUpdate(selected, update);
  };

  let loading = $state(true);
  const setLoading = (update: StateUpdate<typeof loading>) => {
    loading = applyStateUpdate(loading, update);
  };

  let loadError = $state("");
  const setLoadError = (update: StateUpdate<typeof loadError>) => {
    loadError = applyStateUpdate(loadError, update);
  };

  let refreshKey = $state(0);
  const setRefreshKey = (update: StateUpdate<typeof refreshKey>) => {
    refreshKey = applyStateUpdate(refreshKey, update);
  };

  watch(
    () => [offset, path, refreshKey],
    () => {
      let cancelled = false;
      setLoading(true);
      setLoadError("");
      void api
        .listReferenceDirectory({
          request: { path, offset, limit: 100 },
        })
        .then((result) => {
          if (!cancelled) {
            setPage(result);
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
      return () => {
        cancelled = true;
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

  function navigate(nextPath: string | null) {
    setPath(nextPath);
    setOffset(0);
    setPage(null);
  }

  function toggle(pathToToggle: string) {
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(pathToToggle)) {
        next.delete(pathToToggle);
      } else {
        next.add(pathToToggle);
      }
      return next;
    });
  }
</script>

<div
  class="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-labelledby="file-reference-picker-title"
  onmousedown={onCancel}
>
  <div
    role="presentation"
    class="startup-progress-dialog flex h-[min(82vh,42rem)] w-full max-w-2xl flex-col overflow-hidden rounded-xl border shadow-2xl"
    onmousedown={(event) => event.stopPropagation()}
  >
    <div class="flex items-center gap-3 border-b border-zinc-800 px-4 py-3">
      <span
        class="grid size-9 shrink-0 place-items-center rounded-lg bg-zinc-900 text-zinc-400"
      >
        {#if mode === "directory"}<FolderOpen size={16} aria-hidden="true"
          ></FolderOpen>{:else}<File size={16} aria-hidden="true"></File>{/if}
      </span>

      <div class="min-w-0 flex-1">
        <div
          id="file-reference-picker-title"
          class="text-sm font-medium text-zinc-100"
        >
          {#if mode === "directory"}{"Reference directories"}{:else}{"Reference files"}{/if}
        </div>

        <div class="mt-0.5 text-[11px] text-zinc-500">
          Browse locally without opening the system file picker.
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

    <div class="flex items-center gap-2 border-b border-zinc-800 px-3 py-2">
      <button
        type="button"
        class="rounded px-2 py-1 text-xs text-zinc-400 hover:bg-zinc-800 hover:text-zinc-200"
        onclick={() => navigate(null)}>Roots</button
      >

      <button
        type="button"
        class="grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
        title="Parent directory"
        aria-label="Parent directory"
        disabled={!page?.parentPath}
        onclick={() => navigate(page?.parentPath ?? null)}
      >
        <ArrowLeft size={14} aria-hidden="true"></ArrowLeft>
      </button>

      <div
        class="min-w-0 flex-1 truncate rounded bg-zinc-950/60 px-2 py-1.5 font-mono text-[11px] text-zinc-400"
        title={page?.currentPath || "Computer roots"}
      >
        {page?.currentPath || "Computer roots"}
      </div>

      <button
        type="button"
        class="grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800"
        title="Refresh"
        aria-label="Refresh"
        onclick={() => setRefreshKey((current) => current + 1)}
      >
        <RefreshCw size={13} aria-hidden="true"></RefreshCw>
      </button>

      {#if mode === "directory" && page?.currentPath}<button
          type="button"
          class="rounded border border-zinc-700 px-2 py-1 text-[11px] text-zinc-300 hover:bg-zinc-800"
          onclick={() => toggle(page!.currentPath)}
        >
          {#if selected.has(page.currentPath)}{"Unselect current"}{:else}{"Select current"}{/if}
        </button>{/if}
    </div>

    <div class="min-h-0 flex-1 overflow-y-auto p-2">
      {#if loading}<EmptyState text="Loading directory..."
        ></EmptyState>{:else}{#if loadError}<div class="space-y-3 p-3">
            <EmptyState text={loadError}></EmptyState>

            <div class="flex justify-center">
              <button
                type="button"
                class="rounded border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-800"
                onclick={() => navigate(null)}>Browse roots</button
              >
            </div>
          </div>{:else}{#if page?.entries.length}<div class="space-y-0.5">
              {#each page.entries as entry (entry.path)}{@const selectable =
                  entry.kind === mode}
                {@const checked = selected.has(entry.path)}
                <div
                  class="flex min-h-10 items-center gap-2 rounded-lg px-2 hover:bg-zinc-800"
                >
                  <input
                    type="checkbox"
                    class="size-4 shrink-0 accent-sky-500"
                    {checked}
                    disabled={!selectable}
                    aria-label={`Select ${entry.name}`}
                    onchange={() => toggle(entry.path)}
                  />

                  <button
                    type="button"
                    class={entry.kind === "directory"
                      ? "flex min-w-0 flex-1 items-center gap-2 py-2 text-left text-xs text-zinc-200"
                      : selectable
                        ? "flex min-w-0 flex-1 items-center gap-2 py-2 text-left text-xs text-zinc-300"
                        : "flex min-w-0 flex-1 items-center gap-2 py-2 text-left text-xs text-zinc-600"}
                    onclick={() => {
                      if (entry.kind === "directory") {
                        navigate(entry.path);
                      } else if (selectable) {
                        toggle(entry.path);
                      }
                    }}
                  >
                    {#if entry.kind === "directory"}<FolderOpen
                        size={14}
                        class="shrink-0 text-sky-400"
                        aria-hidden="true"
                      ></FolderOpen>{:else}<File
                        size={14}
                        class="shrink-0 text-zinc-500"
                        aria-hidden="true"
                      ></File>{/if}

                    <span class="min-w-0 flex-1 truncate">{entry.name}</span>

                    {#if entry.size != null}<span
                        class="shrink-0 text-[10px] text-zinc-500"
                      >
                        {formatFileSize(entry.size)}
                      </span>{/if}
                  </button>
                </div>{/each}
            </div>{:else}<EmptyState text="This directory is empty"
            ></EmptyState>{/if}{/if}{/if}
    </div>

    <div class="flex items-center gap-2 border-t border-zinc-800 px-4 py-3">
      <button
        type="button"
        class="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
        title="Previous page"
        aria-label="Previous page"
        disabled={loading || offset === 0}
        onclick={() => setOffset((current) => Math.max(0, current - 100))}
      >
        <ArrowLeft size={14} aria-hidden="true"></ArrowLeft>
      </button>

      <button
        type="button"
        class="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
        title="Next page"
        aria-label="Next page"
        disabled={loading || !page?.hasMore}
        onclick={() => setOffset((current) => current + 100)}
      >
        <ChevronRight size={14} aria-hidden="true"></ChevronRight>
      </button>

      <span class="text-[11px] text-zinc-500"
        >{selected.size}
        selected</span
      >

      <div class="min-w-0 flex-1"></div>

      <button
        type="button"
        class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800"
        onclick={onCancel}>Cancel</button
      >

      <button
        type="button"
        class="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-40"
        disabled={selected.size === 0}
        onclick={() => onSelect(Array.from(selected))}>Add selected</button
      >
    </div>
  </div>
</div>
