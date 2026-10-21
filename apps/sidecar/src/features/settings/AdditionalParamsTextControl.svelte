<script lang="ts">
  import type { AdditionalParamControlProps } from "../../api/contracts/settings";
  import { asString } from "../../lib/format";

  let { ui, value, onChange }: AdditionalParamControlProps = $props();
</script>

<input
  class="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
  placeholder={asString(ui.placeholder) ?? "Default"}
  value={typeof value === "string" ? value : ""}
  oninput={(event) => onChange(event.currentTarget.value || undefined)}
/>
