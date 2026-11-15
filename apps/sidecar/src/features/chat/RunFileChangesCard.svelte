<script lang="ts">
  import { FileDiff as FileDiffIcon } from "@lucide/svelte";
  import type { RunFileChanges } from "../../api/contracts/fileChanges";
  let {
    changes,
    expanded,
    onToggle,
    onSelect,
  }: {
    changes: RunFileChanges;
    expanded: boolean;
    onToggle: (open: boolean) => void;
    onSelect: (path: string) => void;
  } = $props();
</script>

<details
  class="my-2 rounded-lg border border-zinc-500/25 text-xs"
  aria-label="Recorded file changes"
  open={expanded}
  ontoggle={(event) => onToggle(event.currentTarget.open)}
>
  <summary class="flex cursor-pointer items-center gap-2 p-3">
    <FileDiffIcon size={16} />
    <span class="flex-1"
      >{changes.files.length} recorded {changes.files.length === 1
        ? "file"
        : "files"}</span
    >
    <span class="font-mono text-green-600">+{changes.additions}</span>
    <span class="font-mono text-red-500">−{changes.deletions}</span>
  </summary>
  <div class="border-t border-zinc-500/20 p-2">
    {#each changes.files as file (file.path)}
      <button
        type="button"
        class="flex w-full items-center gap-2 rounded p-2 text-left hover:bg-zinc-500/10"
        title={`View recorded diff: ${file.path}`}
        aria-label={`View recorded diff: ${file.path}`}
        onclick={() => {
          onSelect(file.path);
        }}
      >
        <span class="min-w-0 flex-1 break-all font-mono"
          >{file.path}{file.interrupted ? " *" : ""}</span
        >
        <span class="shrink-0 font-mono text-green-600">+{file.additions}</span>
        <span class="shrink-0 font-mono text-red-500">−{file.deletions}</span>
      </button>
    {/each}
    {#if changes.unsettledCount}
      <p class="p-2 text-amber-600">
        {changes.unsettledCount} file {changes.unsettledCount === 1
          ? "write is"
          : "writes are"} unconfirmed. Their intended changes are excluded.
      </p>
    {/if}
    <p class="px-2 pt-2 text-[11px] opacity-60">
      Changes recorded by write_file and edit_file, including child agents.
    </p>
  </div>
</details>
