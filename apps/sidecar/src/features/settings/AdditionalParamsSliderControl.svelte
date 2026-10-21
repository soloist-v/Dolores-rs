<script lang="ts">
  import type { AdditionalParamControlProps } from "../../api/contracts/settings";
  import { schemaNumber } from "./utils";
  import AdditionalParamsNumberControl from "./AdditionalParamsNumberControl.svelte";
  import AdditionalParamsDefaultButton from "./AdditionalParamsDefaultButton.svelte";

  let { schema, ui, value, onChange }: AdditionalParamControlProps = $props();

  let minimum = $derived(schemaNumber(schema.minimum));

  let maximum = $derived(schemaNumber(schema.maximum));

  let step = $derived(schemaNumber(schema.multipleOf) ?? 1);

  let schemaDefault = $derived(schemaNumber(schema.default));

  let selectedValue = $derived(
    typeof value === "number" ? value : (schemaDefault ?? minimum),
  );
</script>

{#if minimum === undefined || maximum === undefined || minimum >= maximum}<AdditionalParamsNumberControl
    {schema}
    {ui}
    {value}
    {onChange}
  ></AdditionalParamsNumberControl>{:else}<div class="flex items-center gap-2">
    <input
      class="h-5 min-w-0 flex-1 accent-sky-500"
      type="range"
      min={minimum}
      max={maximum}
      step={step > 0 ? step : 1}
      value={selectedValue}
      oninput={(event) => onChange(Number(event.currentTarget.value))}
    />

    <span class="min-w-12 text-right font-mono text-xs text-zinc-400">
      {#if value === undefined}{"Default"}{:else}{selectedValue}{/if}
    </span>

    {#if value !== undefined}<AdditionalParamsDefaultButton
        active={false}
        onClick={() => onChange(undefined)}
      ></AdditionalParamsDefaultButton>{/if}
  </div>{/if}
