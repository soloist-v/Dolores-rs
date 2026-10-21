<script lang="ts">
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { AddProjectDraft } from "../../api/contracts/composer";
  import { projectNameFromPath } from "./utils";
  import { open } from "../../platform/dialogs";
  import { FolderOpen } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { onMount } from "svelte";

  let {
    draft,
    error,
    onCancel,
    onChange,
    onConfirm,
    saving,
  }: {
    draft: AddProjectDraft;
    error?: string;
    onCancel: () => void;
    onChange: (draft: AddProjectDraft) => void;
    onConfirm: () => void;
    saving: boolean;
  } = $props();

  let nameInputRef: { current: HTMLInputElement | null } = { current: null };

  let pathInputRef: { current: HTMLInputElement | null } = { current: null };

  let nameEdited = $state(untrack(() => Boolean(draft.name)));
  const setNameEdited = (update: StateUpdate<typeof nameEdited>) => {
    nameEdited = applyStateUpdate(nameEdited, update);
  };

  onMount(() => {
    window.requestAnimationFrame(() => pathInputRef.current?.focus());
  });

  function updatePath(path: string, selectGeneratedName = false) {
    const trimmedPath = path.trim();
    onChange({
      name:
        nameEdited || !trimmedPath
          ? draft.name
          : projectNameFromPath(trimmedPath),
      path,
    });
    if (selectGeneratedName && !nameEdited && trimmedPath) {
      window.requestAnimationFrame(() => nameInputRef.current?.select());
    }
  }

  async function chooseDirectory() {
    const selected = await open({
      directory: true,
      multiple: false,
      defaultPath: draft.path.trim() || undefined,
    });
    if (typeof selected === "string") {
      updatePath(selected, true);
    }
  }
</script>

<form
  class="flex min-h-0 flex-1 flex-col"
  onsubmit={(event) => {
    event.preventDefault();
    if (draft.name.trim() && draft.path.trim() && !saving) {
      onConfirm();
    }
  }}
>
  <div class="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
    <label class="block space-y-1.5">
      <span class="text-[11px] font-medium text-zinc-400">Project name</span>

      <input
        bind:this={nameInputRef.current}
        class="h-9 w-full rounded border border-zinc-700 bg-zinc-950 px-3 text-sm text-zinc-200 outline-none focus:border-sky-500"
        maxLength={120}
        value={draft.name}
        disabled={saving}
        oninput={(event) => {
          setNameEdited(true);
          onChange({ ...draft, name: event.currentTarget.value });
        }}
      />
    </label>

    <label class="block space-y-1.5">
      <span class="text-[11px] font-medium text-zinc-400"
        >Project directory</span
      >

      <div
        class="flex h-10 items-center rounded border border-zinc-700 bg-zinc-950 focus-within:border-sky-500"
      >
        <input
          bind:this={pathInputRef.current}
          class="h-full min-w-0 flex-1 bg-transparent px-3 text-xs text-zinc-200 outline-none placeholder:text-zinc-600"
          placeholder="Paste a directory path"
          value={draft.path}
          disabled={saving}
          spellcheck={false}
          oninput={(event) => updatePath(event.currentTarget.value)}
        />

        <button
          type="button"
          class="mr-1 grid size-8 shrink-0 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200 disabled:opacity-40"
          title="Choose directory"
          aria-label="Choose directory"
          disabled={saving}
          onclick={() => void chooseDirectory()}
        >
          <FolderOpen size={14} aria-hidden="true"></FolderOpen>
        </button>
      </div>
    </label>

    {#if error}<div
        class="rounded border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-300"
        role="alert"
      >
        {error}
      </div>{/if}
  </div>

  <div
    class="flex items-center justify-end gap-2 border-t border-zinc-800 px-4 py-3"
  >
    <button
      type="button"
      class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-40"
      disabled={saving}
      onclick={onCancel}>Cancel</button
    >

    <button
      type="submit"
      class="inline-flex min-w-16 items-center justify-center gap-1.5 rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-40"
      disabled={!draft.name.trim() || !draft.path.trim() || saving}
    >
      {#if saving}<LoaderCircle
          size={13}
          class="animate-spin"
          aria-hidden="true"
        ></LoaderCircle>{/if}
      Add</button
    >
  </div>
</form>
