<script lang="ts">
  import { dialogFocus } from "../../lib/dom";
  import IconButton from "../shared/IconButton.svelte";
  import { ArrowLeft } from "@lucide/svelte";
  import { X } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import type { Snippet } from "svelte";
  import { portal } from "../../lib/dom";
  let {
    ariaLabel,
    children,
    headerActions,
    icon,
    onBack,
    onCancel,
    saving,
    subtitle,
    title,
  }: {
    ariaLabel: string;
    children: Snippet;
    headerActions?: Snippet;
    icon: Snippet;
    onBack?: () => void;
    onCancel: () => void;
    saving: boolean;
    subtitle: string;
    title: string;
  } = $props();

  watch(
    () => [onBack, onCancel, saving],
    () => {
      function closeOnEscape(event: globalThis.KeyboardEvent) {
        if (event.key === "Escape" && !saving) {
          (onBack ?? onCancel)();
        }
      }
      window.addEventListener("keydown", closeOnEscape);
      return () => window.removeEventListener("keydown", closeOnEscape);
    },
  );
</script>

<div
  use:portal
  class="startup-progress-overlay fixed inset-0 z-[70] grid place-items-center p-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-label={ariaLabel}
  onmousedown={() => {
    if (!saving) {
      onCancel();
    }
  }}
>
  <div
    role="presentation"
    class="settings-editor-dialog startup-progress-dialog flex max-h-[88vh] flex-col overflow-hidden rounded-xl border shadow-2xl"
    onmousedown={(event) => event.stopPropagation()}
  >
    <div class="flex items-center gap-3 border-b border-zinc-800 px-4 py-3">
      {#if onBack}<span class="grid size-9 shrink-0 place-items-center">
          <IconButton disabled={saving} label="Back" onClick={onBack}>
            <ArrowLeft size={15} aria-hidden="true"></ArrowLeft>
          </IconButton>
        </span>{:else}<span
          class="grid size-9 place-items-center rounded-lg bg-zinc-900 text-zinc-400"
        >
          {@render icon()}
        </span>{/if}

      <div class="min-w-0 flex-1">
        <div class="text-sm font-medium text-zinc-100">{title}</div>

        <div class="mt-0.5 text-[11px] text-zinc-500">{subtitle}</div>
      </div>

      {@render headerActions?.()}

      <IconButton disabled={saving} label="Close" onClick={onCancel}>
        <X size={14}></X>
      </IconButton>
    </div>

    {@render children?.()}
  </div>
</div>
