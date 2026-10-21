<script lang="ts">
  import { Trash2 } from "@lucide/svelte";
  import { X } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { Save } from "@lucide/svelte";

  let {
    deleteLabel,
    onCancel,
    onDelete,
    saveLabel,
    saving,
  }: {
    deleteLabel?: string;
    onCancel: () => void;
    onDelete?: () => void;
    saveLabel: string;
    saving: boolean;
  } = $props();
</script>

<div class="flex items-center gap-2 pt-1">
  {#if onDelete}<button
      type="button"
      class="grid size-8 place-items-center rounded border border-rose-500/40 text-rose-200 hover:bg-rose-500/10 disabled:opacity-60"
      disabled={saving}
      title={deleteLabel}
      aria-label={deleteLabel}
      onclick={onDelete}
    >
      <Trash2 size={14} aria-hidden="true"></Trash2>
    </button>{/if}

  <div class="min-w-0 flex-1"></div>

  <button
    type="button"
    class="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-60"
    disabled={saving}
    title="Cancel"
    aria-label="Cancel"
    onclick={onCancel}
  >
    <X size={14} aria-hidden="true"></X>
  </button>

  <button
    type="submit"
    class="grid size-8 place-items-center rounded border border-sky-500/40 bg-sky-500/10 text-sky-100 hover:bg-sky-500/20 disabled:opacity-60"
    disabled={saving}
    title={saving ? `Saving ${saveLabel.toLowerCase()}` : saveLabel}
    aria-label={saving ? `Saving ${saveLabel.toLowerCase()}` : saveLabel}
  >
    {#if saving}<LoaderCircle size={14} class="animate-spin" aria-hidden="true"
      ></LoaderCircle>{:else}<Save size={14} aria-hidden="true"></Save>{/if}
  </button>
</div>
