<script lang="ts">
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ModelSettings } from "../../api/contracts/settings";
  import type { ProviderSettings } from "../../api/contracts/settings";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import { additionalParamsFields } from "./utils";

  import { errorMessage } from "../../lib/format";
  import { ChevronDown } from "@lucide/svelte";
  import AdditionalParamsEditor from "./AdditionalParamsEditor.svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { api } from "../../api/operations";

  import type { ExecutionSettings } from "../../api/contracts/inputDocument";
  let {
    draftExecution = null,
    setDraftExecution,
    models,
    providers,
    saveModelAdditionalParams,
    session,
    saving,
    setDefaultModel,
  }: {
    draftExecution?: ExecutionSettings | null;
    setDraftExecution?: (value: ExecutionSettings) => void;
    models: ModelSettings[];
    providers: ProviderSettings[];
    saveModelAdditionalParams: (
      model: ModelSettings,
      params: Record<string, unknown>,
    ) => Promise<void>;
    session: SessionSummary | null;
    saving: boolean;
    setDefaultModel: (id: string) => Promise<void>;
  } = $props();

  let openMenu = $state(false);
  const setOpenMenu = (update: StateUpdate<typeof openMenu>) => {
    openMenu = applyStateUpdate(openMenu, update);
  };

  let defaultModel = $derived(models.find((model) => model.isDefault) ?? null);

  let sessionModelId = $state<string | null>(
    untrack(() => session?.currentModelId ?? null),
  );
  const setSessionModelId = (update: StateUpdate<typeof sessionModelId>) => {
    sessionModelId = applyStateUpdate(sessionModelId, update);
  };

  let sessionAdditionalParams = $state<Record<string, unknown>>(
    untrack(() => session?.modelAdditionalParams ?? {}),
  );
  const setSessionAdditionalParams = (
    update: StateUpdate<typeof sessionAdditionalParams>,
  ) => {
    sessionAdditionalParams = applyStateUpdate(sessionAdditionalParams, update);
  };

  let sessionSaving = $state(false);
  const setSessionSaving = (update: StateUpdate<typeof sessionSaving>) => {
    sessionSaving = applyStateUpdate(sessionSaving, update);
  };

  let sessionError = $state<string | null>(null);
  const setSessionError = (update: StateUpdate<typeof sessionError>) => {
    sessionError = applyStateUpdate(sessionError, update);
  };

  let configurationRevision = $state(0);
  let sessionSettingsVersionRef = { current: 0 };

  let selectedModelId = $derived(
    session
      ? (sessionModelId ?? defaultModel?.id ?? null)
      : (draftExecution?.modelId ?? defaultModel?.id ?? null),
  );

  let selectedModel = $derived(
    models.find((model) => model.id === selectedModelId) ?? defaultModel,
  );

  const groupedModels = $derived.by(() => {
    const grouped = new Map<string, ModelSettings[]>();
    for (const model of models) {
      const rows = grouped.get(model.providerId) ?? [];
      rows.push(model);
      grouped.set(model.providerId, rows);
    }
    return grouped;
  });

  const providerRows = $derived.by(() => {
    const providersWithModels = providers.filter((provider) =>
      groupedModels.has(provider.id),
    );
    if (models.length > 0 && providersWithModels.length === 0) {
      return [
        {
          id: "",
          name: "Models",
          iconDataUrl: null,
          baseUrl: "",
          key: "",
          hasKey: false,
        },
      ];
    }
    return providersWithModels;
  });

  let initialProviderId = $derived(
    selectedModel?.providerId || providerRows[0]?.id || "",
  );

  let activeProviderId = $state(untrack(() => initialProviderId));
  const setActiveProviderId = (
    update: StateUpdate<typeof activeProviderId>,
  ) => {
    activeProviderId = applyStateUpdate(activeProviderId, update);
  };

  let menuRef: { current: HTMLDivElement | null } = { current: null };

  const hasParameterControls = $derived.by(() =>
    Boolean(
      selectedModel &&
      additionalParamsFields(selectedModel.additionalParamsSchema).length > 0,
    ),
  );

  watch(
    () => [
      session?.id,
      session?.currentModelId,
      session?.modelAdditionalParams,
    ],
    () => {
      if (!session) {
        setSessionModelId(null);
        setSessionAdditionalParams({});
        setSessionError(null);
        return;
      }
      setSessionModelId(session.currentModelId ?? null);
      setSessionAdditionalParams(session.modelAdditionalParams ?? {});
      setSessionError(null);
    },
  );

  watch(
    () => [openMenu, selectedModel?.providerId, providerRows],
    () => {
      if (openMenu) {
        setActiveProviderId(
          selectedModel?.providerId || providerRows[0]?.id || "",
        );
      }
    },
  );

  watch(
    () => [openMenu],
    () => {
      if (!openMenu) {
        return;
      }
      function closeMenu(event: MouseEvent) {
        if (!menuRef.current?.contains(event.target as Node)) {
          setOpenMenu(false);
        }
      }
      window.addEventListener("mousedown", closeMenu);
      return () => window.removeEventListener("mousedown", closeMenu);
    },
  );

  watch(
    () => [openMenu, session?.id],
    () => {
      if (!openMenu || !session) {
        return;
      }
      const version = ++sessionSettingsVersionRef.current;
      let cancelled = false;
      void api
        .getSessionModelSettings({
          request: { sessionId: session.id },
        })
        .then((settings) => {
          if (!cancelled && sessionSettingsVersionRef.current === version) {
            configurationRevision = settings.revision;
            setSessionModelId(settings.modelId ?? null);
            setSessionAdditionalParams(settings.modelAdditionalParams);
          }
        })
        .catch((caught) => {
          if (!cancelled && sessionSettingsVersionRef.current === version) {
            setSessionError(errorMessage(caught));
          }
        });
      return () => {
        cancelled = true;
      };
    },
  );

  let activeModels = $derived(
    activeProviderId === ""
      ? models
      : (groupedModels.get(activeProviderId) ?? []),
  );

  let parameterValue = $derived(
    session
      ? sessionAdditionalParams
      : (draftExecution?.modelParameters ??
          selectedModel?.defaultAdditionalParams ??
          {}),
  );

  let isSaving = $derived(saving || sessionSaving);

  async function selectModel(model: ModelSettings) {
    setSessionError(null);
    if (!session) {
      setDraftExecution?.({ modelId: model.id, modelParameters: {} });
      return;
    }
    setSessionSaving(true);
    const version = ++sessionSettingsVersionRef.current;
    try {
      const settings = await api.saveSessionModelSettings({
        request: {
          expectedRevision: configurationRevision,
          sessionId: session.id,
          modelId: model.id,
          modelAdditionalParams: {},
        },
      });
      if (sessionSettingsVersionRef.current === version) {
        configurationRevision = settings.revision;
        setSessionModelId(settings.modelId ?? model.id);
        setSessionAdditionalParams(settings.modelAdditionalParams);
      }
    } catch (caught) {
      setSessionError(errorMessage(caught));
    } finally {
      setSessionSaving(false);
    }
  }

  async function saveAdditionalParams(params: Record<string, unknown>) {
    if (!selectedModel) {
      return;
    }
    setSessionError(null);
    if (!session) {
      setDraftExecution?.({
        modelId: selectedModel.id,
        modelParameters: params,
      });
      return;
    }
    setSessionSaving(true);
    const version = ++sessionSettingsVersionRef.current;
    try {
      const settings = await api.saveSessionModelSettings({
        request: {
          expectedRevision: configurationRevision,
          sessionId: session.id,
          modelId: selectedModel.id,
          modelAdditionalParams: params,
        },
      });
      if (sessionSettingsVersionRef.current === version) {
        configurationRevision = settings.revision;
        setSessionModelId(settings.modelId ?? selectedModel.id);
        setSessionAdditionalParams(settings.modelAdditionalParams);
      }
    } catch (caught) {
      setSessionError(errorMessage(caught));
    } finally {
      setSessionSaving(false);
    }
  }
</script>

<div bind:this={menuRef.current} class="relative min-w-0 max-w-[11rem]">
  <button
    type="button"
    class="composer-model-trigger flex h-7 max-w-full items-center gap-1 rounded border border-zinc-700 px-2 text-xs text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100 disabled:opacity-60"
    disabled={isSaving || models.length === 0}
    title={session ? "Session model" : "Default model"}
    aria-expanded={openMenu}
    aria-haspopup="menu"
    onclick={() => setOpenMenu((value) => !value)}
  >
    <span class="min-w-0 truncate">
      {#if selectedModel}{selectedModel.name ||
          selectedModel.apiModel}{:else}{"No models"}{/if}
    </span>

    <ChevronDown size={13} class="shrink-0" aria-hidden="true"></ChevronDown>
  </button>

  {#if openMenu}<div
      class="floating-menu-surface composer-model-menu absolute bottom-9 right-0 z-20 grid overflow-hidden rounded border border-zinc-700 bg-zinc-950 shadow-xl"
    >
      <div
        class="composer-model-providers min-h-0 overflow-auto border-r border-zinc-800 py-1"
      >
        {#each providerRows as provider (provider.id || "all-models")}{@const active =
            provider.id === activeProviderId}
          {@const count =
            provider.id === ""
              ? models.length
              : (groupedModels.get(provider.id)?.length ?? 0)}
          <button
            type="button"
            class={active
              ? "flex w-full items-center gap-2 bg-zinc-800 px-2 py-2 text-left text-xs text-zinc-100"
              : "flex w-full items-center gap-2 px-2 py-2 text-left text-xs text-zinc-400 hover:bg-zinc-900 hover:text-zinc-100"}
            onmouseenter={() => setActiveProviderId(provider.id)}
            onclick={() => setActiveProviderId(provider.id)}
          >
            <span class="min-w-0 flex-1 truncate"
              >{provider.name || provider.baseUrl}</span
            >

            <span class="shrink-0 text-[10px] text-zinc-500">{count}</span>
          </button>{/each}
      </div>

      <div
        class={`composer-model-options flex min-h-0 flex-col ${selectedModel && hasParameterControls ? "has-parameters" : ""}`}
      >
        <div class="composer-model-list min-h-0 flex-1 overflow-auto py-1">
          {#if activeModels.length === 0}<div
              class="px-3 py-4 text-center text-xs text-zinc-500"
            >
              No models
            </div>{:else}{#each activeModels as model (model.id)}{@const selected =
                selectedModel?.id === model.id}
              <button
                type="button"
                disabled={isSaving}
                class={selected
                  ? "flex w-full items-center gap-2 bg-sky-500/10 px-3 py-2 text-left text-xs text-sky-100 disabled:opacity-60"
                  : "flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-900 hover:text-zinc-100 disabled:opacity-60"}
                onclick={() => void selectModel(model)}
              >
                <span class="min-w-0 flex-1 truncate"
                  >{model.name || model.apiModel}</span
                >

                {#if selected}<span
                    class="shrink-0 rounded border border-sky-500/40 px-1 py-0.5 text-[10px] text-sky-200"
                  >
                    {#if session}{"Current"}{:else}{"Default"}{/if}
                  </span>{/if}
              </button>{/each}{/if}
        </div>

        {#if selectedModel && hasParameterControls}<div
            class="composer-model-parameters min-h-0 overflow-auto px-3 py-2"
          >
            <AdditionalParamsEditor
              schema={selectedModel.additionalParamsSchema}
              value={parameterValue}
              onChange={(params) => void saveAdditionalParams(params)}
            ></AdditionalParamsEditor>
          </div>{/if}

        {#if sessionError}<div
            class="border-t border-rose-500/30 px-3 py-2 text-[11px] text-rose-300"
          >
            {sessionError}
          </div>{/if}
      </div>
    </div>{/if}
</div>
