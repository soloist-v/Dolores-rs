<script lang="ts">
  import { open } from "../../platform/dialogs";
  import { insertWorkspaceCommandPath } from "../../app/workspaceOpenerInput";
  import { FolderOpen } from "@lucide/svelte";
  import { api } from "../../api/operations";

  let {
    onChange,
    value,
  }: {
    onChange: (value: string) => void;
    value: string;
  } = $props();

  let inputRef: { current: HTMLInputElement | null } = { current: null };

  let insertionRangeRef: { current: { start: number; end: number } | null } = {
    current: null,
  };

  function captureInsertionRange() {
    const input = inputRef.current;
    insertionRangeRef.current =
      input && document.activeElement === input
        ? {
            start: input.selectionStart ?? value.length,
            end: input.selectionEnd ?? input.selectionStart ?? value.length,
          }
        : null;
  }

  async function chooseExecutable() {
    const selected = await open({
      directory: false,
      multiple: false,
      title: "Select command executable",
    });
    if (typeof selected !== "string") {
      insertionRangeRef.current = null;
      return;
    }
    let path = selected;
    try {
      path = await api.normalizeConfigPath({
        request: { path: selected },
      });
    } catch {
      // An absolute selected path remains valid if normalization is unavailable.
    }
    const result = insertWorkspaceCommandPath(
      value,
      path,
      insertionRangeRef.current,
    );
    insertionRangeRef.current = null;
    onChange(result.value);
    window.requestAnimationFrame(() => {
      const input = inputRef.current;
      input?.focus();
      input?.setSelectionRange(result.caret, result.caret);
    });
  }
</script>

<label class="block">
  <div class="text-[11px] uppercase tracking-wide text-zinc-500">Command</div>

  <div class="mt-1 grid grid-cols-[minmax(0,1fr)_auto] gap-2">
    <input
      bind:this={inputRef.current}
      class="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
      placeholder="Executable name or $&#123;exe_dir&#125;/path/to/app"
      {value}
      oninput={(event) => onChange(event.currentTarget.value)}
    />

    <button
      type="button"
      class="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
      title="Select command executable"
      aria-label="Select command executable"
      onpointerdown={captureInsertionRange}
      onclick={() => void chooseExecutable()}
    >
      <FolderOpen size={14} aria-hidden="true"></FolderOpen>
    </button>
  </div>
</label>
