<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ModelSettings } from "../../api/contracts/settings";
  import type { ProviderTemplate } from "../../api/contracts/settings";
  import type { ProviderSettings } from "../../api/contracts/settings";
  import type { SaveModelRequest } from "../../api/contracts/settings";
  import type { SaveProviderRequest } from "../../api/contracts/settings";
  import type { ModelManagementDialog } from "../../api/contracts/settings";
  import { Plus } from "@lucide/svelte";
  import ProviderDialog from "./ProviderDialog.svelte";
  import ModelDialog from "./ModelDialog.svelte";
  import SettingsDeleteDialog from "./SettingsDeleteDialog.svelte";
  import SettingsMuted from "./SettingsMuted.svelte";
  import ProviderListItem from "./ProviderListItem.svelte";
  import ProviderModelListItem from "./ProviderModelListItem.svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    deleteModel,
    deleteProvider,
    models,
    providerTemplates,
    providers,
    saveModel,
    saveProvider,
    saving,
    setDefaultModel,
  }: {
    deleteModel: (id: string) => Promise<boolean>;
    deleteProvider: (id: string) => Promise<boolean>;
    models: ModelSettings[];
    providerTemplates: ProviderTemplate[];
    providers: ProviderSettings[];
    saveModel: (request: SaveModelRequest) => Promise<boolean>;
    saveProvider: (request: SaveProviderRequest) => Promise<boolean>;
    saving: boolean;
    setDefaultModel: (id: string) => void;
  } = $props();

  let expandedProviderIds = $state<Set<string>>((() => new Set())());
  const setExpandedProviderIds = (
    update: StateUpdate<typeof expandedProviderIds>,
  ) => {
    expandedProviderIds = applyStateUpdate(expandedProviderIds, update);
  };

  let dialog = $state<ModelManagementDialog | null>(null);
  const setDialog = (update: StateUpdate<typeof dialog>) => {
    dialog = applyStateUpdate(dialog, update);
  };

  const modelsByProvider = $derived.by(() => {
    const grouped = new Map<string, ModelSettings[]>();
    for (const model of models) {
      const rows = grouped.get(model.providerId) ?? [];
      rows.push(model);
      grouped.set(model.providerId, rows);
    }
    return grouped;
  });

  let dialogProviderId = $derived(
    dialog && "providerId" in dialog ? dialog.providerId : null,
  );

  let dialogModelId = $derived(
    dialog && "modelId" in dialog ? dialog.modelId : null,
  );

  let activeProvider = $derived(
    dialogProviderId
      ? (providers.find((provider) => provider.id === dialogProviderId) ?? null)
      : null,
  );

  let activeModel = $derived(
    dialogModelId
      ? (models.find((model) => model.id === dialogModelId) ?? null)
      : null,
  );

  watch(
    () => [activeModel, activeProvider, dialogModelId, dialogProviderId],
    () => {
      if (dialogProviderId && !activeProvider) {
        setDialog(null);
      } else if (dialogModelId && !activeModel) {
        setDialog(null);
      }
    },
  );

  function toggleProvider(providerId: string) {
    setExpandedProviderIds((current) => {
      const next = new Set(current);
      if (next.has(providerId)) {
        next.delete(providerId);
      } else {
        next.add(providerId);
      }
      return next;
    });
  }

  function expandProvider(providerId: string) {
    setExpandedProviderIds((current) => {
      if (current.has(providerId)) {
        return current;
      }
      const next = new Set(current);
      next.add(providerId);
      return next;
    });
  }
</script>

<div class="model-management">
  <div class="model-management-header">
    <h3 class="model-management-title">Model Management</h3>

    <div class="model-management-actions">
      <button
        type="button"
        class="model-management-add-button"
        disabled={saving}
        title="Add provider"
        aria-label="Add provider"
        onclick={() => setDialog({ kind: "new-provider" })}
      >
        <span>Add provider</span>

        <Plus size={14} aria-hidden="true"></Plus>
      </button>
    </div>
  </div>

  {#if dialog?.kind === "new-provider"}<ProviderDialog
      {providerTemplates}
      {saving}
      onCancel={() => setDialog(null)}
      onSave={async (request) => {
        if (await saveProvider(request)) {
          setDialog(null);
        }
      }}
    ></ProviderDialog>{/if}

  {#if dialog?.kind === "edit-provider" && activeProvider}<ProviderDialog
      provider={activeProvider}
      {providerTemplates}
      {saving}
      onCancel={() => setDialog(null)}
      onSave={async (request) => {
        if (await saveProvider(request)) {
          setDialog(null);
        }
      }}
    ></ProviderDialog>{/if}

  {#if dialog?.kind === "new-model"}<ModelDialog
      defaultProviderId={dialog.providerId}
      {providers}
      {providerTemplates}
      {saving}
      onCancel={() => setDialog(null)}
      onSave={async (request) => {
        if (await saveModel(request)) {
          expandProvider(request.providerId);
          setDialog(null);
        }
      }}
    ></ModelDialog>{/if}

  {#if dialog?.kind === "edit-model" && activeModel}<ModelDialog
      model={activeModel}
      {providers}
      {providerTemplates}
      {saving}
      onCancel={() => setDialog(null)}
      onSave={async (request) => {
        if (await saveModel(request)) {
          expandProvider(request.providerId);
          setDialog(null);
        }
      }}
    ></ModelDialog>{/if}

  {#if dialog?.kind === "delete-provider" && activeProvider}<SettingsDeleteDialog
      description={`Delete ${activeProvider.name || activeProvider.baseUrl} and its ${
        modelsByProvider.get(activeProvider.id)?.length ?? 0
      } configured models?`}
      label="Delete provider"
      {saving}
      onCancel={() => setDialog(null)}
      onConfirm={async () => {
        if (await deleteProvider(activeProvider.id)) {
          setDialog(null);
        }
      }}
    ></SettingsDeleteDialog>{/if}

  {#if dialog?.kind === "delete-model" && activeModel}<SettingsDeleteDialog
      description={`Delete ${activeModel.name || activeModel.apiModel} from ${
        activeModel.providerName || "this provider"
      }?`}
      label="Delete model"
      {saving}
      onCancel={() => setDialog(null)}
      onConfirm={async () => {
        if (await deleteModel(activeModel.id)) {
          setDialog(null);
        }
      }}
    ></SettingsDeleteDialog>{/if}

  {#if providers.length === 0}<div class="model-provider-empty">
      <SettingsMuted text="No providers configured"></SettingsMuted>
    </div>{:else}<div class="model-provider-list">
      {#each providers as provider (provider.id)}{@const providerModels =
          modelsByProvider.get(provider.id) ?? []}
        {@const expanded = expandedProviderIds.has(provider.id)}
        <div class={`model-provider-group ${expanded ? "is-expanded" : ""}`}>
          <ProviderListItem
            {expanded}
            modelCount={providerModels.length}
            onAddModel={() =>
              setDialog({ kind: "new-model", providerId: provider.id })}
            onDelete={() =>
              setDialog({ kind: "delete-provider", providerId: provider.id })}
            onEdit={() =>
              setDialog({ kind: "edit-provider", providerId: provider.id })}
            onToggle={() => toggleProvider(provider.id)}
            {provider}
            {saving}
          ></ProviderListItem>

          {#if expanded}<div class="model-provider-models">
              {#if providerModels.length === 0}<button
                  type="button"
                  class="model-provider-models-empty"
                  disabled={saving}
                  onclick={() =>
                    setDialog({ kind: "new-model", providerId: provider.id })}
                  >No models. Add one</button
                >{:else}{#each providerModels as model (model.id)}<ProviderModelListItem
                    {model}
                    {saving}
                    onDelete={() =>
                      setDialog({ kind: "delete-model", modelId: model.id })}
                    onEdit={() =>
                      setDialog({ kind: "edit-model", modelId: model.id })}
                    onSetDefault={() => setDefaultModel(model.id)}
                  ></ProviderModelListItem>{/each}{/if}
            </div>{/if}
        </div>{/each}
    </div>{/if}
</div>
