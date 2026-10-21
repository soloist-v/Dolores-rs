<script lang="ts">
  import { dialogFocus } from "../../lib/dom";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import SettingsCheckbox from "../settings/SettingsCheckbox.svelte";

  let {
    deleteWorkspace,
    session,
    setDeleteWorkspace,
    onCancel,
    onConfirm,
  }: {
    deleteWorkspace: boolean;
    session: SessionSummary;
    setDeleteWorkspace: (value: boolean) => void;
    onCancel: () => void;
    onConfirm: () => void;
  } = $props();

  let hasWorkspace = $derived(session.workspace.trim().length > 0);
</script>

<div
  class="modal-overlay fixed inset-0 z-50 grid place-items-center px-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-label="Delete session"
>
  <div
    class="modal-surface w-full max-w-sm rounded border border-zinc-700 bg-zinc-950 p-3 shadow-2xl"
  >
    <div class="text-sm font-medium text-zinc-100">Delete this session?</div>

    <div class="mt-2 text-xs leading-5 text-zinc-400">
      This removes the session record and session directory. Workspace deletion
      is optional.
    </div>

    <div class="mt-3 rounded border border-zinc-800 bg-zinc-900/50 p-2">
      <div class="truncate text-xs font-medium text-zinc-100">
        {session.title}
      </div>

      <div
        class="mt-1 truncate text-[11px] text-zinc-500"
        title={session.workspace}
      >
        {session.workspace || "No workspace"}
      </div>
    </div>

    <div class="mt-3">
      <SettingsCheckbox
        checked={deleteWorkspace}
        disabled={!hasWorkspace}
        label="Delete workspace directory"
        onChange={setDeleteWorkspace}
      ></SettingsCheckbox>
    </div>

    {#if deleteWorkspace}<div
        class="mt-2 rounded border border-rose-500/30 bg-rose-500/10 px-2 py-1.5 text-[11px] leading-4 text-rose-100"
      >
        This will delete the workspace directory from disk. Please confirm the
        path above.
      </div>{/if}

    <div class="modal-actions mt-4 flex flex-wrap justify-end gap-2">
      <button
        type="button"
        class="rounded border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-900"
        onclick={onCancel}>Cancel</button
      >

      <button
        type="button"
        class="rounded border border-rose-500/40 bg-rose-500/15 px-3 py-1.5 text-xs text-rose-100 hover:bg-rose-500/25"
        onclick={onConfirm}>Delete</button
      >
    </div>
  </div>
</div>
