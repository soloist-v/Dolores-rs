<script lang="ts">
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SaveProviderRequest } from "../../api/contracts/settings";
  import type { ProviderSettings } from "../../api/contracts/settings";
  import type { ProviderTemplate } from "../../api/contracts/settings";
  import type { ApiProtocol } from "../../api/contracts/settings";

  import SettingsCheckbox from "./SettingsCheckbox.svelte";
  import SettingsInput from "./SettingsInput.svelte";
  import ProviderIcon from "./ProviderIcon.svelte";
  import IconButton from "../shared/IconButton.svelte";
  import { Image } from "@lucide/svelte";
  import { X } from "@lucide/svelte";
  import { API_PROTOCOL_OPTIONS } from "./utils";
  import { Trash2 } from "@lucide/svelte";
  import { Save } from "@lucide/svelte";
  import SettingsFormActions from "./SettingsFormActions.svelte";

  let {
    dialog = false,
    onCancel,
    onDelete,
    onSave,
    provider,
    providerTemplates,
    saving,
  }: {
    dialog?: boolean;
    onCancel: () => void;
    onDelete?: () => void;
    onSave: (request: SaveProviderRequest) => void;
    provider?: ProviderSettings;
    providerTemplates: ProviderTemplate[];
    saving: boolean;
  } = $props();

  let editing = $derived(Boolean(provider));

  let templateId = $state("");
  const setTemplateId = (update: StateUpdate<typeof templateId>) => {
    templateId = applyStateUpdate(templateId, update);
  };

  let selectedTemplate = $derived(
    providerTemplates.find((template) => template.id === templateId),
  );

  let baseUrlTemplateId = $state("");
  const setBaseUrlTemplateId = (
    update: StateUpdate<typeof baseUrlTemplateId>,
  ) => {
    baseUrlTemplateId = applyStateUpdate(baseUrlTemplateId, update);
  };

  let selectedBaseUrl = $derived(
    selectedTemplate?.baseUrls.find(
      (baseUrl) => baseUrl.id === baseUrlTemplateId,
    ) ?? selectedTemplate?.baseUrls[0],
  );

  let importTemplateModels = $state(true);
  const setImportTemplateModels = (
    update: StateUpdate<typeof importTemplateModels>,
  ) => {
    importTemplateModels = applyStateUpdate(importTemplateModels, update);
  };

  let name = $state(untrack(() => provider?.name ?? ""));
  const setName = (update: StateUpdate<typeof name>) => {
    name = applyStateUpdate(name, update);
  };

  let iconDataUrl = $state(untrack(() => provider?.iconDataUrl ?? null));
  const setIconDataUrl = (update: StateUpdate<typeof iconDataUrl>) => {
    iconDataUrl = applyStateUpdate(iconDataUrl, update);
  };

  let iconError = $state<string | null>(null);
  const setIconError = (update: StateUpdate<typeof iconError>) => {
    iconError = applyStateUpdate(iconError, update);
  };

  let iconFileInputRef: { current: HTMLInputElement | null } = {
    current: null,
  };

  let baseUrl = $state(untrack(() => provider?.baseUrl ?? ""));
  const setBaseUrl = (update: StateUpdate<typeof baseUrl>) => {
    baseUrl = applyStateUpdate(baseUrl, update);
  };

  let key = $state(untrack(() => provider?.key ?? ""));
  const setKey = (update: StateUpdate<typeof key>) => {
    key = applyStateUpdate(key, update);
  };

  let apiProtocol = $state<ApiProtocol>(
    untrack(() => provider?.apiProtocol ?? "open_ai_chat_completions"),
  );
  const setApiProtocol = (update: StateUpdate<typeof apiProtocol>) => {
    apiProtocol = applyStateUpdate(apiProtocol, update);
  };

  function selectTemplate(id: string) {
    setTemplateId(id);
    const template = providerTemplates.find((row) => row.id === id);
    if (!template) {
      setBaseUrlTemplateId("");
      return;
    }
    setName(template.name);
    setIconDataUrl(template.iconDataUrl);
    setIconError(null);
    setApiProtocol(template.apiProtocol);
    const firstBaseUrl = template.baseUrls[0];
    if (firstBaseUrl) {
      setBaseUrlTemplateId(firstBaseUrl.id);
      setBaseUrl(firstBaseUrl.baseUrl);
    }
  }

  function selectIconFile(file: globalThis.File | undefined) {
    if (!file) {
      return;
    }
    if (!["image/png", "image/jpeg", "image/webp"].includes(file.type)) {
      setIconError("Choose a PNG, JPEG, or WebP image.");
      return;
    }
    if (file.size > 128 * 1024) {
      setIconError("Icon must be 128 KiB or smaller.");
      return;
    }
    const reader = new FileReader();
    reader.addEventListener("load", () => {
      if (typeof reader.result === "string") {
        setIconDataUrl(reader.result);
        setIconError(null);
      }
    });
    reader.addEventListener("error", () =>
      setIconError("Could not read the icon file."),
    );
    reader.readAsDataURL(file);
  }
</script>

<form
  class={dialog ? "flex min-h-0 flex-1 flex-col" : ""}
  onsubmit={(event) => {
    event.preventDefault();
    const templateModels =
      !editing && selectedTemplate && importTemplateModels
        ? selectedTemplate.models.map((model, index) => ({
            name: model.name,
            apiModel: model.apiModel,
            apiProtocol: model.apiProtocol,
            providerId: "",
            isDefault: index === 0,
            maxRetries: model.maxRetries,
            maxContextTokens: model.maxContextTokens,
            maxCompletionTokens: model.maxCompletionTokens,
            maxParallelToolCalls: model.maxParallelToolCalls,
            temperature: model.temperature,
            additionalParamsSchema: model.additionalParamsSchema,
            defaultAdditionalParams: model.defaultAdditionalParams,
            inputModalities: model.inputModalities,
            outputModalities: model.outputModalities,
          }))
        : [];
    onSave({
      id: provider?.id,
      name,
      iconDataUrl,
      baseUrl: selectedBaseUrl?.baseUrl ?? baseUrl,
      key,
      apiProtocol,
      models: templateModels,
    });
  }}
>
  <div
    class={dialog
      ? "min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-3"
      : "space-y-2"}
  >
    {#if !editing}
      <label class="block">
        <div class="text-[11px] uppercase tracking-wide text-zinc-500">
          Template
        </div>

        <select
          class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          value={templateId}
          onchange={(event) => selectTemplate(event.currentTarget.value)}
        >
          <option value="">Custom provider</option>

          {#each providerTemplates as template (template.id)}<option
              value={template.id}
            >
              {template.name}
            </option>{/each}
        </select>
      </label>

      {#if selectedTemplate && selectedTemplate.baseUrls.length > 0}<label
          class="block"
        >
          <div class="text-[11px] uppercase tracking-wide text-zinc-500">
            Base URL
          </div>

          <select
            class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
            value={selectedBaseUrl?.id ?? ""}
            onchange={(event) => {
              const nextId = event.currentTarget.value;
              const next = selectedTemplate.baseUrls.find(
                (row) => row.id === nextId,
              );
              setBaseUrlTemplateId(nextId);
              if (next) {
                setBaseUrl(next.baseUrl);
              }
            }}
          >
            {#each selectedTemplate.baseUrls as row (row.id)}<option
                value={row.id}
              >
                {row.label}
              </option>{/each}
          </select>

          <div
            class="mt-1 truncate text-[11px] text-zinc-500"
            title={selectedBaseUrl?.baseUrl}
          >
            {selectedBaseUrl?.baseUrl}
          </div>
        </label>{/if}

      {#if selectedTemplate && selectedTemplate.models.length > 0}<SettingsCheckbox
          checked={importTemplateModels}
          label={`Import ${selectedTemplate.models.length} template models`}
          onChange={setImportTemplateModels}
        ></SettingsCheckbox>{/if}
    {/if}

    <SettingsInput label="Provider name" value={name} onChange={setName}
    ></SettingsInput>

    <div>
      <div class="text-[11px] uppercase tracking-wide text-zinc-500">Icon</div>

      <div class="mt-1 flex items-center gap-2">
        <ProviderIcon {iconDataUrl}></ProviderIcon>

        <input
          bind:this={iconFileInputRef.current}
          class="sr-only"
          type="file"
          accept="image/png,image/jpeg,image/webp"
          onchange={(event) => {
            selectIconFile(event.currentTarget.files?.[0]);
            event.currentTarget.value = "";
          }}
        />

        <IconButton
          label="Choose provider icon"
          onClick={() => iconFileInputRef.current?.click()}
        >
          <Image size={13} aria-hidden="true"></Image>
        </IconButton>

        {#if iconDataUrl}<IconButton
            label="Use default provider icon"
            onClick={() => {
              setIconDataUrl(null);
              setIconError(null);
            }}
          >
            <X size={13} aria-hidden="true"></X>
          </IconButton>{/if}
      </div>

      {#if iconError}<div class="mt-1 text-[11px] text-rose-300">
          {iconError}
        </div>{/if}
    </div>

    {#if !selectedTemplate}<SettingsInput
        label="Base URL"
        value={baseUrl}
        onChange={setBaseUrl}
      ></SettingsInput>{/if}

    <label class="block">
      <div class="text-[11px] uppercase tracking-wide text-zinc-500">
        Default API type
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

    <SettingsInput label="API key" type="password" value={key} onChange={setKey}
    ></SettingsInput>
  </div>

  {#if dialog}<div
      class="flex flex-wrap items-center gap-2 border-t border-zinc-800 px-4 py-3"
    >
      {#if onDelete}<button
          type="button"
          disabled={saving}
          class="grid size-8 place-items-center rounded border border-rose-500/40 text-rose-200 hover:bg-rose-500/10 disabled:opacity-50"
          title="Delete provider"
          aria-label="Delete provider"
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
        {#if saving}{"Saving..."}{:else}{#if editing}{"Save provider"}{:else}{"Add provider"}{/if}{/if}
      </button>
    </div>{:else}<SettingsFormActions
      deleteLabel={onDelete ? "Delete provider" : undefined}
      {saving}
      saveLabel="Save provider"
      {onCancel}
      {onDelete}
    ></SettingsFormActions>{/if}
</form>
