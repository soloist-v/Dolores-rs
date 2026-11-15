<script lang="ts">
  import type { CoreConfigSettings } from "../../api/contracts/settings";
  import type { ModelSettings } from "../../api/contracts/settings";
  import type { SaveCoreConfigRequest } from "../../api/contracts/settings";
  import CoreConfigModelSelect from "./CoreConfigModelSelect.svelte";
  import { createAutoSavingSettings } from "../../lib/autosave.svelte";

  let {
    config,
    models,
    saveCoreConfig,
  }: {
    config: CoreConfigSettings;
    models: ModelSettings[];
    saveCoreConfig: (request: SaveCoreConfigRequest) => Promise<void>;
  } = $props();

  const draftEditor = createAutoSavingSettings(
    () => config,
    (value) => saveCoreConfig(value),
    0,
  );
  let draft = $derived(draftEditor.value);
  const setDraft = draftEditor.set;

  function updateModel(key: keyof CoreConfigSettings, value: string) {
    setDraft((current) => ({ ...current, [key]: value }));
  }
</script>

<div class="settings-list agent-settings-list">
  <CoreConfigModelSelect
    description="Used for newly-created main sessions without an explicit model."
    label="Main agent"
    {models}
    value={draft.mainModelId}
    onChange={(value) => updateModel("mainModelId", value)}
  ></CoreConfigModelSelect>

  <CoreConfigModelSelect
    description="Used when Dolores creates a context recovery agent."
    label="Recovery agent"
    {models}
    value={draft.recoveryModelId}
    onChange={(value) => updateModel("recoveryModelId", value)}
  ></CoreConfigModelSelect>

  <p class="text-xs opacity-60">
    Child agents inherit the model and generation settings of the calling agent.
  </p>
</div>
