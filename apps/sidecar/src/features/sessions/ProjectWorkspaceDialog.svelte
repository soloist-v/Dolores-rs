<script lang="ts">
  import { focusElement } from "../../lib/dom";
  import { dialogFocus } from "../../lib/dom";
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ProjectSummary } from "../../api/contracts/sessions";
  import { open } from "../../platform/dialogs";
  import ProjectFolderIcon from "./ProjectFolderIcon.svelte";
  import { X } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { FolderOpen } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { onMount } from "svelte";

  let {
    project,
    onCancel,
    onConfirm,
  }: {
    project: ProjectSummary;
    onCancel: () => void;
    onConfirm: (workspace: string) => void;
  } = $props();

  let workspace = $state(untrack(() => project.rootPath ?? ""));
  const setWorkspace = (update: StateUpdate<typeof workspace>) => {
    workspace = applyStateUpdate(workspace, update);
  };

  let choosingDirectory = $state(false);
  const setChoosingDirectory = (
    update: StateUpdate<typeof choosingDirectory>,
  ) => {
    choosingDirectory = applyStateUpdate(choosingDirectory, update);
  };

  let inputRef: { current: HTMLInputElement | null } = { current: null };

  onMount(() => {
    const frame = window.requestAnimationFrame(() => {
      inputRef.current?.focus();
      inputRef.current?.select();
    });
    return () => window.cancelAnimationFrame(frame);
  });

  watch(
    () => [choosingDirectory, onCancel],
    () => {
      function closeOnEscape(event: globalThis.KeyboardEvent) {
        if (event.key === "Escape" && !choosingDirectory) {
          onCancel();
        }
      }
      window.addEventListener("keydown", closeOnEscape);
      return () => window.removeEventListener("keydown", closeOnEscape);
    },
  );

  async function chooseDirectory() {
    setChoosingDirectory(true);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        defaultPath: workspace.trim() || project.rootPath || undefined,
      });
      if (typeof selected === "string") {
        setWorkspace(selected);
        window.requestAnimationFrame(() => {
          inputRef.current?.focus();
          inputRef.current?.select();
        });
      }
    } finally {
      setChoosingDirectory(false);
    }
  }
</script>

<div
  class="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-labelledby="project-workspace-title"
  onmousedown={() => {
    if (!choosingDirectory) {
      onCancel();
    }
  }}
>
  <div
    role="presentation"
    class="startup-progress-dialog flex w-full max-w-md flex-col overflow-hidden rounded-lg border shadow-2xl"
    onmousedown={(event) => event.stopPropagation()}
  >
    <div
      class="flex min-h-12 items-center gap-3 border-b border-zinc-800 px-4 py-3"
    >
      <ProjectFolderIcon></ProjectFolderIcon>

      <div
        id="project-workspace-title"
        class="min-w-0 flex-1 truncate text-sm font-medium text-zinc-100"
      >
        {project.name}
      </div>

      <button
        type="button"
        class="grid size-8 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200 disabled:opacity-40"
        title="Close"
        aria-label="Close"
        disabled={choosingDirectory}
        onclick={onCancel}
      >
        <X size={14} aria-hidden="true"></X>
      </button>
    </div>

    <form
      onsubmit={(event) => {
        event.preventDefault();
        if (!choosingDirectory) {
          onConfirm(workspace);
        }
      }}
    >
      <div class="p-4">
        <label class="block space-y-1.5">
          <span class="text-[11px] font-medium text-zinc-400"
            >Session directory</span
          >

          <div
            class="flex h-10 items-center rounded border border-zinc-700 bg-zinc-950"
          >
            <input
              bind:this={inputRef.current}
              use:focusElement
              class="h-full min-w-0 flex-1 bg-transparent px-3 text-xs text-zinc-200 outline-none placeholder:text-zinc-600"
              placeholder="Choose or paste a directory"
              value={workspace}
              disabled={choosingDirectory}
              spellcheck={false}
              oninput={(event) => setWorkspace(event.currentTarget.value)}
            />

            <button
              type="button"
              class="mr-1 grid size-8 shrink-0 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200 disabled:opacity-40"
              title="Choose directory"
              aria-label="Choose directory"
              disabled={choosingDirectory}
              onclick={() => void chooseDirectory()}
            >
              {#if choosingDirectory}<LoaderCircle
                  size={14}
                  class="animate-spin"
                  aria-hidden="true"
                ></LoaderCircle>{:else}<FolderOpen size={14} aria-hidden="true"
                ></FolderOpen>{/if}
            </button>
          </div>
        </label>
      </div>

      <div
        class="modal-actions flex items-center justify-end gap-2 border-t border-zinc-800 px-4 py-3"
      >
        <button
          type="button"
          class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-40"
          disabled={choosingDirectory}
          onclick={onCancel}>Cancel</button
        >

        <button
          type="submit"
          class="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-40"
          disabled={choosingDirectory}>Add</button
        >
      </div>
    </form>
  </div>
</div>
