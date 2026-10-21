<script lang="ts">
  import { dialogFocus } from "../../lib/dom";
  import type { ChatItem } from "../../api/contracts/chat";

  let {
    item,
    busy,
    onCancel,
    onConfirm,
  }: {
    item: ChatItem;
    busy: boolean;
    onCancel: () => void;
    onConfirm: () => void;
  } = $props();

  let preview = $derived((item.content || "").trim());

  let previewLines = $derived(
    preview
      .split(/\r?\n/)
      .slice(0, 6)
      .map((line) => (line.length > 200 ? `${line.slice(0, 200)}…` : line))
      .join("\n"),
  );

  let previewTruncated = $derived(preview.length > previewLines.length);
</script>

<div
  class="modal-overlay fixed inset-0 z-50 grid place-items-center px-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-label="Reset conversation"
>
  <div
    class="modal-surface w-full max-w-sm rounded border border-zinc-700 bg-zinc-950 p-3 shadow-2xl"
  >
    <div class="text-sm font-medium text-zinc-100">
      Reset conversation from this message?
    </div>

    <div class="mt-2 text-xs leading-5 text-zinc-400">
      The selected prompt and every reply that came after it will be deleted
      from this session's history. The prompt itself will be copied back into
      the composer so you can edit and resend.
    </div>

    <pre
      class="mt-3 max-h-40 overflow-auto whitespace-pre-wrap break-words rounded border border-zinc-800 bg-zinc-900/50 px-2 py-1.5 text-xs leading-5 text-zinc-200">
{previewLines || "(empty prompt)"}

{#if previewTruncated}{"\n…"}{/if}
</pre>

    <div class="modal-actions mt-4 flex flex-wrap justify-end gap-2">
      <button
        type="button"
        class="rounded border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-900"
        onclick={onCancel}
        disabled={busy}>Cancel</button
      >

      <button
        type="button"
        class="rounded border border-rose-500/40 bg-rose-500/15 px-3 py-1.5 text-xs text-rose-100 hover:bg-rose-500/25 disabled:opacity-60"
        onclick={onConfirm}
        disabled={busy}
      >
        {#if busy}{"Resetting…"}{:else}{"Reset"}{/if}
      </button>
    </div>
  </div>
</div>
