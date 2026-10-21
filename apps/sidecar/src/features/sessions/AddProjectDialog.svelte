<script lang="ts">
  import { dialogFocus } from "../../lib/dom";
  import type { AddProjectDraft } from "../../api/contracts/composer";
  import { FolderPlus } from "@lucide/svelte";
  import { X } from "@lucide/svelte";
  import ProjectDraftForm from "../composer/ProjectDraftForm.svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    draft,
    onCancel,
    onChange,
    onConfirm,
    saving,
  }: {
    draft: AddProjectDraft;
    onCancel: () => void;
    onChange: (draft: AddProjectDraft) => void;
    onConfirm: () => void;
    saving: boolean;
  } = $props();

  watch(
    () => [onCancel, saving],
    () => {
      function closeOnEscape(event: globalThis.KeyboardEvent) {
        if (event.key === "Escape" && !saving) {
          onCancel();
        }
      }
      window.addEventListener("keydown", closeOnEscape);
      return () => window.removeEventListener("keydown", closeOnEscape);
    },
  );
</script>

<div
  class="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-labelledby="add-project-title"
  onmousedown={() => {
    if (!saving) {
      onCancel();
    }
  }}
>
  <div
    role="presentation"
    class="startup-progress-dialog flex max-h-[min(78vh,38rem)] w-full max-w-md flex-col overflow-hidden rounded-lg border shadow-2xl"
    onmousedown={(event) => event.stopPropagation()}
  >
    <div
      class="flex min-h-12 items-center gap-3 border-b border-zinc-800 px-4 py-3"
    >
      <FolderPlus size={16} class="shrink-0 text-zinc-400" aria-hidden="true"
      ></FolderPlus>

      <div
        id="add-project-title"
        class="min-w-0 flex-1 text-sm font-medium text-zinc-100"
      >
        Add project
      </div>

      <button
        type="button"
        class="grid size-8 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200 disabled:opacity-40"
        title="Close"
        aria-label="Close"
        disabled={saving}
        onclick={onCancel}
      >
        <X size={14} aria-hidden="true"></X>
      </button>
    </div>

    <ProjectDraftForm {draft} {saving} {onCancel} {onChange} {onConfirm}
    ></ProjectDraftForm>
  </div>
</div>
