<script lang="ts">
  import { X } from "@lucide/svelte";

  let { message, onClose }: { message: string; onClose: () => void } = $props();
</script>

<div
  class="error-toast fixed left-2 right-2 top-10 z-50 rounded border shadow-lg backdrop-blur"
>
  <div class="grid grid-cols-[minmax(0,1fr)_auto] gap-2 p-2">
    <div
      class="error-toast-message max-h-32 overflow-auto whitespace-pre-wrap break-words text-xs leading-5"
    >
      {message}
    </div>

    <button
      type="button"
      class="error-toast-close grid size-6 place-items-center rounded"
      title="Close"
      aria-label="Close error"
      onclick={onClose}
    >
      <X size={14} aria-hidden="true"></X>
    </button>
  </div>
</div>
