<script lang="ts">
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SettingsOverview } from "../../api/contracts/settings";
  import type { SaveConfigSettingsRequest } from "../../api/contracts/settings";
  import SettingsField from "./SettingsField.svelte";
  import ConfigSubsection from "./ConfigSubsection.svelte";
  import StringListEditor from "../shared/StringListEditor.svelte";
  import SettingsInput from "./SettingsInput.svelte";
  import { Save } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    overview,
    saveConfigSettings,
    saveConfigYaml,
    saving,
  }: {
    overview: SettingsOverview;
    saveConfigSettings: (request: SaveConfigSettingsRequest) => void;
    saveConfigYaml: (content: string) => void;
    saving: boolean;
  } = $props();

  let agentModelId = $state(
    untrack(() => overview.configSettings.agentModelId),
  );
  const setAgentModelId = (update: StateUpdate<typeof agentModelId>) => {
    agentModelId = applyStateUpdate(agentModelId, update);
  };

  let agentRules = $state(untrack(() => overview.configSettings.agentRules));
  const setAgentRules = (update: StateUpdate<typeof agentRules>) => {
    agentRules = applyStateUpdate(agentRules, update);
  };

  let toolsManifests = $state(
    untrack(() => overview.configSettings.toolsManifests),
  );
  const setToolsManifests = (update: StateUpdate<typeof toolsManifests>) => {
    toolsManifests = applyStateUpdate(toolsManifests, update);
  };

  let commandTimeoutMaxMs = $state(
    untrack(() => overview.configSettings.commandTimeoutMaxMs),
  );
  const setCommandTimeoutMaxMs = (
    update: StateUpdate<typeof commandTimeoutMaxMs>,
  ) => {
    commandTimeoutMaxMs = applyStateUpdate(commandTimeoutMaxMs, update);
  };

  let content = $state(untrack(() => overview.configYaml));
  const setContent = (update: StateUpdate<typeof content>) => {
    content = applyStateUpdate(content, update);
  };

  watch(
    () => [overview],
    () => {
      setAgentModelId(overview.configSettings.agentModelId);
      setAgentRules(overview.configSettings.agentRules);
      setToolsManifests(overview.configSettings.toolsManifests);
      setCommandTimeoutMaxMs(overview.configSettings.commandTimeoutMaxMs);
      setContent(overview.configYaml);
    },
  );
</script>

<div class="space-y-3">
  <SettingsField label="config.yaml" value={overview.configYamlPath}
  ></SettingsField>

  <form
    class="space-y-3"
    onsubmit={(event) => {
      event.preventDefault();
      saveConfigSettings({
        agentModelId,
        agentRules,
        toolsManifests,
        commandTimeoutMaxMs,
      });
    }}
  >
    <ConfigSubsection title="agent">
      <label class="block">
        <div class="text-[11px] uppercase tracking-wide text-zinc-500">
          Model
        </div>

        <select
          class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          value={agentModelId}
          onchange={(event) => setAgentModelId(event.currentTarget.value)}
        >
          <option value="">None (use database default)</option>

          {#each overview.models as model (model.id)}<option value={model.id}>
              {#if model.isDefault}{`${model.name || model.apiModel} · ${model.apiModel} · default`}{:else}{`${model.name || model.apiModel} · ${model.apiModel}`}{/if}
            </option>{/each}
        </select>
      </label>

      <StringListEditor
        addLabel="Add rule"
        label="Extra rules"
        value={agentRules}
        onChange={setAgentRules}
      ></StringListEditor>
    </ConfigSubsection>

    <ConfigSubsection title="tools">
      <StringListEditor
        addLabel="Add manifest"
        label="Manifests"
        value={toolsManifests}
        onChange={setToolsManifests}
      ></StringListEditor>

      <SettingsInput
        label="Command timeout max ms"
        value={commandTimeoutMaxMs}
        onChange={setCommandTimeoutMaxMs}
      ></SettingsInput>
    </ConfigSubsection>

    <div class="flex justify-end">
      <button
        type="submit"
        class="rounded border border-sky-500/40 bg-sky-500/10 px-3 py-1.5 text-xs font-medium text-sky-100 hover:bg-sky-500/20 disabled:opacity-60"
        disabled={saving}
      >
        {#if saving}{"Saving..."}{:else}{"Save config"}{/if}
      </button>
    </div>
  </form>

  <details class="rounded border border-zinc-800">
    <summary
      class="cursor-pointer list-none px-3 py-2 text-sm font-medium text-zinc-100 hover:bg-zinc-900/60"
      >Raw YAML</summary
    >

    <form
      class="space-y-2 border-t border-zinc-800 p-2"
      onsubmit={(event) => {
        event.preventDefault();
        saveConfigYaml(content);
      }}
    >
      <textarea
        class="min-h-80 w-full resize-y rounded border border-zinc-800 bg-zinc-950 p-2 font-mono text-xs leading-5 text-zinc-300 outline-none focus:border-sky-500"
        value={content}
        spellcheck={false}
        oninput={(event) => setContent(event.currentTarget.value)}></textarea>

      <div class="flex justify-end">
        <button
          type="submit"
          class="rounded border border-sky-500/40 bg-sky-500/10 px-3 py-1.5 text-xs font-medium text-sky-100 hover:bg-sky-500/20 disabled:opacity-60"
          disabled={saving}
        >
          {#if saving}{"Saving..."}{:else}{"Save raw YAML"}{/if}
        </button>
      </div>
    </form>
  </details>

  <div class="text-[11px] leading-5 text-zinc-500">
    Saved to Data home/config.yaml. Structured fields update the same YAML file.
  </div>
</div>
