<script lang="ts">
  import { Check } from "@lucide/svelte";

  let {
    checked,
    disabled = false,
    hideLabel = false,
    label,
    onChange,
  }: {
    checked: boolean;
    disabled?: boolean;
    hideLabel?: boolean;
    label: string;
    onChange: (checked: boolean) => void;
  } = $props();
</script>

<label
  class={`settings-checkbox inline-flex select-none items-center gap-2 text-xs text-zinc-300 ${disabled ? "cursor-not-allowed opacity-50" : "cursor-pointer"}`}
>
  <input
    type="checkbox"
    class="settings-checkbox-input sr-only"
    {checked}
    {disabled}
    onchange={(event) => onChange(event.currentTarget.checked)}
  />

  <span
    class="settings-checkbox-control grid size-4 shrink-0 place-items-center rounded-[4px] border"
    aria-hidden="true"
  >
    {#if checked}<Check size={12} strokeWidth={3}></Check>{/if}
  </span>

  <span class={hideLabel ? "sr-only" : undefined}>{label}</span>
</label>
