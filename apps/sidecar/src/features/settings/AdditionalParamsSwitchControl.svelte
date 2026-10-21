<script lang="ts">
  import type { AdditionalParamControlProps } from "../../api/contracts/settings";
  import AdditionalParamsDefaultButton from "./AdditionalParamsDefaultButton.svelte";

  let { ui, value, onChange }: AdditionalParamControlProps = $props();

  let trueValue = $derived(ui.trueValue ?? true);

  let falseValue = $derived(ui.falseValue ?? false);

  let checked = $derived(Object.is(value, trueValue));
</script>

<div class="flex items-center gap-2">
  <button
    type="button"
    role="switch"
    aria-label={typeof ui.label === "string"
      ? ui.label
      : "Additional parameter"}
    aria-checked={checked}
    class={`relative h-5 w-9 rounded-full transition-colors ${
      checked ? "bg-sky-500" : "bg-zinc-700"
    }`}
    onclick={() => onChange(checked ? falseValue : trueValue)}
  >
    <span
      class={`absolute top-0.5 size-4 rounded-full bg-white transition-transform ${
        checked ? "translate-x-4" : "translate-x-0.5"
      }`}
    ></span>
  </button>

  <span class="text-xs text-zinc-400"
    >{#if checked}{"On"}{:else}{"Off"}{/if}</span
  >

  {#if value !== undefined}<AdditionalParamsDefaultButton
      active={false}
      onClick={() => onChange(undefined)}
    ></AdditionalParamsDefaultButton>{/if}
</div>
