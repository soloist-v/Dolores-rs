<script lang="ts">
  import type { AdditionalParamControlProps } from "../../api/contracts/settings";
  import { additionalParamEnum } from "./utils";
  import AdditionalParamsTextControl from "./AdditionalParamsTextControl.svelte";
  import { formatAdditionalParamOption } from "./utils";

  let { schema, value, onChange }: AdditionalParamControlProps = $props();

  let options = $derived(additionalParamEnum(schema));

  let selectedIndex = $derived(
    options.findIndex((option) => Object.is(option, value)),
  );
</script>

{#if options.length === 0}<AdditionalParamsTextControl
    {schema}
    ui={{}}
    {value}
    {onChange}
  ></AdditionalParamsTextControl>{:else}<select
    class="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
    value={selectedIndex >= 0 ? String(selectedIndex) : ""}
    onchange={(event) => {
      const index = Number.parseInt(event.currentTarget.value, 10);
      onChange(
        Number.isInteger(index) && options[index] !== undefined
          ? options[index]
          : undefined,
      );
    }}
  >
    <option value="">Default</option>

    {#each options as option, index (`${String(option)}-${index}`)}<option
        value={index}
      >
        {formatAdditionalParamOption(option)}
      </option>{/each}
  </select>{/if}
