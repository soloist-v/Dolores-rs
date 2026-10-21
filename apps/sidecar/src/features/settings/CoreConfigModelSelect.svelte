<script lang="ts">
  import type { ModelSettings } from "../../api/contracts/settings";

  let {
    description,
    label,
    models,
    onChange,
    value,
  }: {
    description: string;
    label: string;
    models: ModelSettings[];
    onChange: (value: string) => void;
    value: string;
  } = $props();

  let configuredModelMissing = $derived(
    Boolean(value) && !models.some((model) => model.id === value),
  );
</script>

<label class="settings-preference-row agent-model-preference">
  <div class="settings-preference-copy">
    <div class="settings-preference-title">{label}</div>

    <div class="settings-preference-description">{description}</div>
  </div>

  <select
    class="settings-preference-control h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
    {value}
    onchange={(event) => onChange(event.currentTarget.value)}
  >
    <option value="">Use main model</option>

    {#if configuredModelMissing}<option {value}
        >{value}
        · unavailable</option
      >{/if}

    {#each models as model (model.id)}<option value={model.id}>
        {#if model.providerName}{`${model.providerName} · ${model.name || model.apiModel}`}{:else}{model.name ||
            model.apiModel}{/if}
      </option>{/each}
  </select>
</label>
