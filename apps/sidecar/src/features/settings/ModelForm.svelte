<script lang="ts">
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ModelSettings } from "../../api/contracts/settings";
  import type { SaveModelRequest } from "../../api/contracts/settings";
  import type { ProviderSettings } from "../../api/contracts/settings";
  import type { ProviderTemplate } from "../../api/contracts/settings";
  import type { ApiProtocol } from "../../api/contracts/settings";
  import { formatTokenLimitInput } from "./utils";
  import { stringifyJson } from "../chat/utils";
  import { parseAdditionalParamsObject } from "./utils";
  import { parseNonNegativeInt } from "../../lib/format";
  import { parseOptionalPositiveInt } from "../../lib/format";
  import { parseOptionalNonNegativeInt } from "../../lib/format";
  import { parseOptionalFloat } from "../../lib/format";
  import SettingsInput from "./SettingsInput.svelte";
  import { API_PROTOCOL_OPTIONS } from "./utils";
  import ModalitySelector from "./ModalitySelector.svelte";
  import SettingsTextarea from "./SettingsTextarea.svelte";
  import AdditionalParamsEditor from "./AdditionalParamsEditor.svelte";
  import SettingsCheckbox from "./SettingsCheckbox.svelte";
  import { Trash2 } from "@lucide/svelte";
  import { Save } from "@lucide/svelte";
  import SettingsFormActions from "./SettingsFormActions.svelte";

  let {
    defaultProviderId,
    dialog = false,
    model,
    onCancel,
    onDelete,
    onSave,
    providers,
    providerTemplates,
    saving,
  }: {
    defaultProviderId?: string;
    dialog?: boolean;
    model?: ModelSettings;
    onCancel: () => void;
    onDelete?: () => void;
    onSave: (request: SaveModelRequest) => void;
    providers: ProviderSettings[];
    providerTemplates: ProviderTemplate[];
    saving: boolean;
  } = $props();

  let initialProviderId = $derived(
    model?.providerId ?? defaultProviderId ?? providers[0]?.id ?? "",
  );

  let providerId = $state(untrack(() => initialProviderId));
  const setProviderId = (update: StateUpdate<typeof providerId>) => {
    providerId = applyStateUpdate(providerId, update);
  };

  let name = $state(untrack(() => model?.name ?? ""));
  const setName = (update: StateUpdate<typeof name>) => {
    name = applyStateUpdate(name, update);
  };

  let apiModel = $state(untrack(() => model?.apiModel ?? ""));
  const setApiModel = (update: StateUpdate<typeof apiModel>) => {
    apiModel = applyStateUpdate(apiModel, update);
  };

  let apiProtocol = $state<ApiProtocol>(
    untrack(
      () =>
        model?.apiProtocol ??
        providers.find((provider) => provider.id === initialProviderId)
          ?.apiProtocol ??
        "open_ai_chat_completions",
    ),
  );
  const setApiProtocol = (update: StateUpdate<typeof apiProtocol>) => {
    apiProtocol = applyStateUpdate(apiProtocol, update);
  };

  let isDefault = $state(
    untrack(() => model?.isDefault ?? providers.length === 1),
  );
  const setIsDefault = (update: StateUpdate<typeof isDefault>) => {
    isDefault = applyStateUpdate(isDefault, update);
  };

  let maxRetries = $state(untrack(() => String(model?.maxRetries ?? 2)));
  const setMaxRetries = (update: StateUpdate<typeof maxRetries>) => {
    maxRetries = applyStateUpdate(maxRetries, update);
  };

  let maxContextTokens = $state(
    untrack(() => formatTokenLimitInput(model?.maxContextTokens)),
  );
  const setMaxContextTokens = (
    update: StateUpdate<typeof maxContextTokens>,
  ) => {
    maxContextTokens = applyStateUpdate(maxContextTokens, update);
  };

  let maxCompletionTokens = $state(
    untrack(() => formatTokenLimitInput(model?.maxCompletionTokens)),
  );
  const setMaxCompletionTokens = (
    update: StateUpdate<typeof maxCompletionTokens>,
  ) => {
    maxCompletionTokens = applyStateUpdate(maxCompletionTokens, update);
  };

  let maxParallelToolCalls = $state(
    untrack(() =>
      model?.maxParallelToolCalls != null && model.maxParallelToolCalls > 0
        ? String(model.maxParallelToolCalls)
        : "",
    ),
  );
  const setMaxParallelToolCalls = (
    update: StateUpdate<typeof maxParallelToolCalls>,
  ) => {
    maxParallelToolCalls = applyStateUpdate(maxParallelToolCalls, update);
  };

  let temperature = $state(
    untrack(() =>
      model?.temperature != null && model.temperature > 0
        ? String(model.temperature)
        : "",
    ),
  );
  const setTemperature = (update: StateUpdate<typeof temperature>) => {
    temperature = applyStateUpdate(temperature, update);
  };

  let webSearch = $state<import("../../api/contracts/settings").SearchMode>(
    untrack(() => model?.webSearch ?? "local"),
  );
  let inputModalities = $state(
    untrack(() => model?.inputModalities ?? ["text"]),
  );
  const setInputModalities = (update: StateUpdate<typeof inputModalities>) => {
    inputModalities = applyStateUpdate(inputModalities, update);
  };

  let outputModalities = $state(
    untrack(() => model?.outputModalities ?? ["text"]),
  );
  const setOutputModalities = (
    update: StateUpdate<typeof outputModalities>,
  ) => {
    outputModalities = applyStateUpdate(outputModalities, update);
  };

  let additionalParamsSchema = $state(
    untrack(() => model?.additionalParamsSchema ?? {}),
  );
  const setAdditionalParamsSchema = (
    update: StateUpdate<typeof additionalParamsSchema>,
  ) => {
    additionalParamsSchema = applyStateUpdate(additionalParamsSchema, update);
  };

  let defaultAdditionalParams = $state(
    untrack(() => (() => model?.defaultAdditionalParams ?? {})()),
  );
  const setDefaultAdditionalParams = (
    update: StateUpdate<typeof defaultAdditionalParams>,
  ) => {
    defaultAdditionalParams = applyStateUpdate(defaultAdditionalParams, update);
  };

  let additionalParamsSchemaJson = $state(
    untrack(() => (() => stringifyJson(model?.additionalParamsSchema ?? {}))()),
  );
  const setAdditionalParamsSchemaJson = (
    update: StateUpdate<typeof additionalParamsSchemaJson>,
  ) => {
    additionalParamsSchemaJson = applyStateUpdate(
      additionalParamsSchemaJson,
      update,
    );
  };

  let defaultAdditionalParamsJson = $state(
    untrack(() =>
      (() => stringifyJson(model?.defaultAdditionalParams ?? {}))(),
    ),
  );
  const setDefaultAdditionalParamsJson = (
    update: StateUpdate<typeof defaultAdditionalParamsJson>,
  ) => {
    defaultAdditionalParamsJson = applyStateUpdate(
      defaultAdditionalParamsJson,
      update,
    );
  };

  let additionalParamsSchemaError = $state<string | null>(null);
  const setAdditionalParamsSchemaError = (
    update: StateUpdate<typeof additionalParamsSchemaError>,
  ) => {
    additionalParamsSchemaError = applyStateUpdate(
      additionalParamsSchemaError,
      update,
    );
  };

  let defaultAdditionalParamsError = $state<string | null>(null);
  const setDefaultAdditionalParamsError = (
    update: StateUpdate<typeof defaultAdditionalParamsError>,
  ) => {
    defaultAdditionalParamsError = applyStateUpdate(
      defaultAdditionalParamsError,
      update,
    );
  };

  let modelTemplateId = $state("");
  const setModelTemplateId = (update: StateUpdate<typeof modelTemplateId>) => {
    modelTemplateId = applyStateUpdate(modelTemplateId, update);
  };

  const modelTemplates = $derived.by(() =>
    providerTemplates.flatMap((providerTemplate) =>
      providerTemplate.models.map((template, index) => ({
        id: `${providerTemplate.id}:${index}`,
        label: `${providerTemplate.name} · ${template.name || template.apiModel}`,
        template,
      })),
    ),
  );

  function applyModelTemplate(id: string) {
    setModelTemplateId(id);
    const selection = modelTemplates.find((item) => item.id === id);
    if (!selection) {
      return;
    }
    const template = selection.template;
    setName(template.name);
    setApiModel(template.apiModel);
    setApiProtocol(template.apiProtocol);
    setMaxRetries(String(template.maxRetries));
    setMaxContextTokens(formatTokenLimitInput(template.maxContextTokens));
    setMaxCompletionTokens(formatTokenLimitInput(template.maxCompletionTokens));
    setMaxParallelToolCalls(String(template.maxParallelToolCalls));
    setTemperature(
      template.temperature > 0 ? String(template.temperature) : "",
    );
    setAdditionalParamsSchema(template.additionalParamsSchema);
    const templateDefaults = template.defaultAdditionalParams;
    setDefaultAdditionalParams(templateDefaults);
    setAdditionalParamsSchemaJson(
      stringifyJson(template.additionalParamsSchema),
    );
    setDefaultAdditionalParamsJson(stringifyJson(templateDefaults));
    setAdditionalParamsSchemaError(null);
    setDefaultAdditionalParamsError(null);
    setInputModalities(template.inputModalities);
    setOutputModalities(template.outputModalities);
  }

  function updateAdditionalParamsSchemaJson(value: string) {
    setAdditionalParamsSchemaJson(value);
    const parsed = parseAdditionalParamsObject(value);
    if ("error" in parsed) {
      setAdditionalParamsSchemaError(parsed.error);
      return;
    }
    setAdditionalParamsSchema(parsed.value);
    setAdditionalParamsSchemaError(null);
  }

  function updateDefaultAdditionalParamsJson(value: string) {
    setDefaultAdditionalParamsJson(value);
    const parsed = parseAdditionalParamsObject(value);
    if ("error" in parsed) {
      setDefaultAdditionalParamsError(parsed.error);
      return;
    }
    setDefaultAdditionalParams(parsed.value);
    setDefaultAdditionalParamsError(null);
  }
</script>

<form
  class={dialog ? "flex min-h-0 flex-1 flex-col" : ""}
  onsubmit={(event) => {
    event.preventDefault();
    const schema = parseAdditionalParamsObject(additionalParamsSchemaJson);
    const defaults = parseAdditionalParamsObject(defaultAdditionalParamsJson);
    if ("error" in schema || "error" in defaults) {
      setAdditionalParamsSchemaError("error" in schema ? schema.error : null);
      setDefaultAdditionalParamsError(
        "error" in defaults ? defaults.error : null,
      );
      return;
    }
    onSave({
      id: model?.id,
      providerId,
      name,
      apiModel,
      apiProtocol,
      isDefault,
      maxRetries: parseNonNegativeInt(maxRetries),
      maxContextTokens: parseOptionalPositiveInt(maxContextTokens),
      maxCompletionTokens: parseOptionalPositiveInt(maxCompletionTokens),
      maxParallelToolCalls: parseOptionalNonNegativeInt(maxParallelToolCalls),
      temperature: parseOptionalFloat(temperature),
      additionalParamsSchema: schema.value,
      defaultAdditionalParams: defaults.value,
      webSearch,
      inputModalities,
      outputModalities,
    });
  }}
>
  <div
    class={dialog
      ? "min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-3"
      : "space-y-2"}
  >
    {#if !model && modelTemplates.length > 0}<label class="block">
        <div class="text-[11px] uppercase tracking-wide text-zinc-500">
          Model template
        </div>

        <select
          class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          value={modelTemplateId}
          onchange={(event) => applyModelTemplate(event.currentTarget.value)}
        >
          <option value="">Custom model</option>

          {#each modelTemplates as template (template.id)}<option
              value={template.id}
            >
              {template.label}
            </option>{/each}
        </select>
      </label>{/if}

    <label class="block">
      <div class="text-[11px] uppercase tracking-wide text-zinc-500">
        Provider
      </div>

      <select
        class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
        value={providerId}
        onchange={(event) => {
          const nextProviderId = event.currentTarget.value;
          setProviderId(nextProviderId);
          const nextProvider = providers.find(
            (provider) => provider.id === nextProviderId,
          );
          if (nextProvider) {
            setApiProtocol(nextProvider.apiProtocol);
          }
        }}
      >
        {#each providers as provider (provider.id)}<option value={provider.id}>
            {provider.name || provider.baseUrl}
          </option>{/each}
      </select>
    </label>

    <SettingsInput label="Display name" value={name} onChange={setName}
    ></SettingsInput>

    <SettingsInput label="API model" value={apiModel} onChange={setApiModel}
    ></SettingsInput>

    <label class="block">
      <div class="text-[11px] uppercase tracking-wide text-zinc-500">
        API protocol
      </div>

      <select
        class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
        value={apiProtocol}
        onchange={(event) =>
          setApiProtocol(event.currentTarget.value as ApiProtocol)}
      >
        {#each API_PROTOCOL_OPTIONS as option (option.value)}<option
            value={option.value}
          >
            {option.label}
          </option>{/each}
      </select>
    </label>

    <SettingsInput
      label="Max retries"
      value={maxRetries}
      onChange={setMaxRetries}
    ></SettingsInput>

    <div class="grid grid-cols-1 gap-2 min-[420px]:grid-cols-2">
      <SettingsInput
        label="Max parallel tool calls"
        placeholder="default 16 · 0 or 1 disables parallel calls"
        value={maxParallelToolCalls}
        onChange={setMaxParallelToolCalls}
      ></SettingsInput>

      <SettingsInput
        label="Temperature"
        placeholder="0.7"
        value={temperature}
        onChange={setTemperature}
      ></SettingsInput>
    </div>

    <div class="grid grid-cols-1 gap-2 min-[420px]:grid-cols-2">
      <SettingsInput
        label="Max context tokens"
        placeholder="auto"
        value={maxContextTokens}
        onChange={setMaxContextTokens}
      ></SettingsInput>

      <SettingsInput
        label="Max completion tokens"
        placeholder="auto"
        value={maxCompletionTokens}
        onChange={setMaxCompletionTokens}
      ></SettingsInput>
    </div>

    <label class="flex flex-col gap-1 text-xs">
      Web search
      <select
        class="settings-field rounded border px-2 py-2"
        bind:value={webSearch}
      >
        <option value="local">Local search</option>
        <option value="native">Provider native search</option>
        <option value="auto">Auto (native when supported)</option>
      </select>
    </label>
    <ModalitySelector
      label="Input modalities"
      value={inputModalities}
      onChange={setInputModalities}
    ></ModalitySelector>

    <ModalitySelector
      label="Output modalities"
      value={outputModalities}
      onChange={setOutputModalities}
    ></ModalitySelector>

    <section class="space-y-2 border-t border-zinc-800 pt-3">
      <div class="text-[11px] uppercase tracking-wide text-zinc-500">
        Additional parameters
      </div>

      <SettingsTextarea
        label="Additional parameters schema (JSON)"
        value={additionalParamsSchemaJson}
        onChange={updateAdditionalParamsSchemaJson}
      ></SettingsTextarea>

      {#if additionalParamsSchemaError}<div class="text-[11px] text-rose-300">
          {additionalParamsSchemaError}
        </div>{/if}

      <SettingsTextarea
        label="Default additional parameters (JSON)"
        value={defaultAdditionalParamsJson}
        onChange={updateDefaultAdditionalParamsJson}
      ></SettingsTextarea>

      {#if defaultAdditionalParamsError}<div class="text-[11px] text-rose-300">
          {defaultAdditionalParamsError}
        </div>{/if}
    </section>

    <AdditionalParamsEditor
      schema={additionalParamsSchema}
      value={defaultAdditionalParams}
      onChange={(value) => {
        setDefaultAdditionalParams(value);
        setDefaultAdditionalParamsJson(stringifyJson(value));
        setDefaultAdditionalParamsError(null);
      }}
    ></AdditionalParamsEditor>

    <SettingsCheckbox
      checked={isDefault}
      label="Set as default model"
      onChange={setIsDefault}
    ></SettingsCheckbox>
  </div>

  {#if dialog}<div
      class="flex flex-wrap items-center gap-2 border-t border-zinc-800 px-4 py-3"
    >
      {#if onDelete}<button
          type="button"
          disabled={saving}
          class="grid size-8 place-items-center rounded border border-rose-500/40 text-rose-200 hover:bg-rose-500/10 disabled:opacity-50"
          title="Delete model"
          aria-label="Delete model"
          onclick={onDelete}
        >
          <Trash2 size={14} aria-hidden="true"></Trash2>
        </button>{/if}

      <div class="min-w-0 flex-1"></div>

      <button
        type="button"
        disabled={saving}
        class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
        onclick={onCancel}>Cancel</button
      >

      <button
        type="submit"
        disabled={saving}
        class="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
      >
        {#if saving}{"Saving..."}{:else}{#if model}{"Save model"}{:else}{"Add model"}{/if}{/if}
      </button>
    </div>{:else}<SettingsFormActions
      deleteLabel={onDelete ? "Delete model" : undefined}
      {saving}
      saveLabel="Save model"
      {onCancel}
      {onDelete}
    ></SettingsFormActions>{/if}
</form>
