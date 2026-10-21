<script lang="ts">
  import type { AdditionalParamControlProps } from "../../api/contracts/settings";
  import { schemaNumber } from "./utils";

  let { schema, value, onChange }: AdditionalParamControlProps = $props();

  let minimum = $derived(schemaNumber(schema.minimum));

  let maximum = $derived(schemaNumber(schema.maximum));

  let step = $derived(schemaNumber(schema.multipleOf));
</script>

<input
  class="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
  type="number"
  min={minimum}
  max={maximum}
  {step}
  placeholder="Default"
  value={typeof value === "number" ? String(value) : ""}
  oninput={(event) => {
    const nextValue = event.currentTarget.value.trim();
    if (!nextValue) {
      onChange(undefined);
      return;
    }
    const parsed = Number(nextValue);
    if (Number.isFinite(parsed)) {
      onChange(parsed);
    }
  }}
/>
