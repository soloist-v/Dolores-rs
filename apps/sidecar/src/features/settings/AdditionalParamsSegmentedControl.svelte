<script lang="ts">
  import type { AdditionalParamControlProps } from "../../api/contracts/settings";
  import { additionalParamEnum } from "./utils";
  import AdditionalParamsTextControl from "./AdditionalParamsTextControl.svelte";
  import AdditionalParamsDefaultButton from "./AdditionalParamsDefaultButton.svelte";
  import { formatAdditionalParamOption } from "./utils";

  let { schema, value, onChange }: AdditionalParamControlProps = $props();

  let options = $derived(additionalParamEnum(schema));
</script>

{#if options.length === 0}<AdditionalParamsTextControl
    {schema}
    ui={{}}
    {value}
    {onChange}
  ></AdditionalParamsTextControl>{:else}<div class="flex flex-wrap gap-1">
    <AdditionalParamsDefaultButton
      active={value === undefined}
      onClick={() => onChange(undefined)}
    ></AdditionalParamsDefaultButton>

    {#each options as option, index (`${String(option)}-${index}`)}{@const active =
        Object.is(value, option)}
      <button
        type="button"
        class={`h-8 min-w-14 rounded px-2 text-xs transition-colors ${
          active
            ? "bg-sky-500 text-white"
            : "bg-zinc-900 text-zinc-300 hover:bg-zinc-800"
        }`}
        aria-pressed={active}
        onclick={() => onChange(option)}
      >
        {formatAdditionalParamOption(option)}
      </button>{/each}
  </div>{/if}
