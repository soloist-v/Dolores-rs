<script lang="ts">
  import { X } from "@lucide/svelte";
  import { api } from "../../api/operations";
  import type {
    FileDiff,
    RunFileChanges,
  } from "../../api/contracts/fileChanges";
  import { dialogFocus, portal } from "../../lib/dom";
  let {
    sessionId,
    runId,
    path,
    revision,
    onClose,
  }: {
    sessionId: string;
    runId: string;
    path: string;
    revision: RunFileChanges | undefined;
    onClose: () => void;
  } = $props();
  let diff = $state<FileDiff | null>(null);
  let error = $state<string | null>(null);
  let retry = $state(0);
  $effect(() => {
    const id = sessionId,
      run = runId,
      target = path;
    void revision;
    void retry;
    error = null;
    let disposed = false;
    void api
      .fileChangeDiff({ sessionId: id, runId: run, path: target })
      .then((result) => {
        if (!disposed) diff = result;
      })
      .catch((caught) => {
        if (!disposed) error = String(caught);
      });
    return () => {
      disposed = true;
    };
  });
</script>

<div
  role="dialog"
  aria-modal="true"
  aria-label="File changes"
  tabindex="-1"
  use:portal
  use:dialogFocus
  class="tool-inspector-backdrop"
  onmousedown={() => {
    onClose();
  }}
  onkeydown={(event) => {
    if (event.key === "Escape") onClose();
  }}
>
  <div
    role="presentation"
    class="tool-inspector-dialog"
    style="grid-template-rows:auto minmax(0,1fr)"
    onmousedown={(event) => event.stopPropagation()}
  >
    <div class="tool-inspector-header">
      <span class="min-w-0 break-all font-mono text-xs">{path}</span>
      <button
        type="button"
        class="tool-inspector-icon-button"
        aria-label="Close file changes"
        onclick={() => {
          onClose();
        }}><X size={16} /></button
      >
    </div>
    <div class="min-h-0 overflow-auto p-3 text-xs">
      {#if error}
        <p role="alert">{error}</p>
        <button
          type="button"
          class="mt-2 underline"
          onclick={() => {
            retry++;
          }}>Retry</button
        >
      {:else if diff}
        {#if diff.interrupted}<p class="mb-2 text-amber-500">
            External changes interrupted this file's history. Each recorded
            segment is shown separately.
          </p>{/if}
        {#if !diff.patch}<p>No line changes.</p>{/if}
        <pre
          class="m-0 font-mono leading-5">{#each diff.patch.split("\n") as line}<span
              class={line.startsWith("+") && !line.startsWith("+++")
                ? "text-green-500"
                : line.startsWith("-") && !line.startsWith("---")
                  ? "text-red-400"
                  : line.startsWith("@@")
                    ? "text-sky-500"
                    : ""}>{line}{"\n"}</span
            >{/each}</pre>
        {#if diff.truncated}<p class="mt-2 text-amber-500">
            Diff preview truncated at 512 KiB.
          </p>{/if}
      {:else}<p role="status">Loading recorded diff…</p>{/if}
    </div>
  </div>
</div>
