<script lang="ts">
  import { focusElement } from "../../lib/dom";
  import { dialogFocus } from "../../lib/dom";
  import type { SessionSummary } from "../../api/contracts/sessions";

  let {
    session,
    title,
    setTitle,
    onCancel,
    onConfirm,
  }: {
    session: SessionSummary;
    title: string;
    setTitle: (value: string) => void;
    onCancel: () => void;
    onConfirm: () => void;
  } = $props();
</script>

<div
  class="modal-overlay fixed inset-0 z-50 grid place-items-center px-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-label="Rename session"
>
  <form
    class="modal-surface w-full max-w-sm rounded border border-zinc-700 bg-zinc-950 p-3 shadow-2xl"
    onsubmit={(event) => {
      event.preventDefault();
      onConfirm();
    }}
  >
    <div class="text-sm font-medium text-zinc-100">Rename session</div>

    <div class="mt-2 text-xs leading-5 text-zinc-400">
      Give this session a stable title for the session list.
    </div>

    <input
      use:focusElement
      class="mt-3 h-9 w-full rounded border border-zinc-800 bg-zinc-900 px-3 text-sm text-zinc-100 outline-none focus:border-sky-500"
      value={title}
      oninput={(event) => setTitle(event.currentTarget.value)}
    />

    <div
      class="mt-2 truncate text-[11px] text-zinc-500"
      title={session.workspace}
    >
      {session.workspace || "No workspace"}
    </div>

    <div class="modal-actions mt-4 flex flex-wrap justify-end gap-2">
      <button
        type="button"
        class="rounded border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-900"
        onclick={onCancel}>Cancel</button
      >

      <button
        type="submit"
        class="rounded border border-sky-500/40 bg-sky-500/15 px-3 py-1.5 text-xs text-sky-100 hover:bg-sky-500/25"
        >Rename</button
      >
    </div>
  </form>
</div>
