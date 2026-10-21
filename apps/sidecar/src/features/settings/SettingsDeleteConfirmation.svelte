<script lang="ts">
  import { CircleAlert } from "@lucide/svelte";

  let {
    description,
    label,
    onCancel,
    onConfirm,
    saving,
  }: {
    description: string;
    label: string;
    onCancel: () => void;
    onConfirm: () => void;
    saving: boolean;
  } = $props();
</script>

<div class="flex min-h-64 flex-col justify-between gap-6 px-4 py-5">
  <div class="flex gap-3 rounded border border-rose-500/30 bg-rose-500/10 p-3">
    <CircleAlert
      size={18}
      class="mt-0.5 shrink-0 text-rose-300"
      aria-hidden="true"
    ></CircleAlert>

    <div>
      <div class="text-sm font-medium text-rose-100">Confirm deletion</div>

      <div class="mt-1 text-xs leading-5 text-rose-200/80">{description}</div>
    </div>
  </div>

  <div class="flex justify-end gap-2">
    <button
      type="button"
      disabled={saving}
      class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
      onclick={onCancel}>Cancel</button
    >

    <button
      type="button"
      disabled={saving}
      class="rounded bg-rose-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-rose-400 disabled:opacity-50"
      onclick={onConfirm}
    >
      {#if saving}{"Deleting..."}{:else}{label}{/if}
    </button>
  </div>
</div>
