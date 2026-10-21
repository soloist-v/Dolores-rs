<script lang="ts">
  import { onMount } from "svelte";
  import { LoaderCircle, Plus, Terminal } from "@lucide/svelte";
  import { subscribe, type Unsubscribe } from "../../api/client";
  import {
    DATA_CHANGED_EVENT,
    CONNECTION_RESTORED_EVENT,
  } from "../../api/events";
  import type {
    DataChangedNotification,
    NodeInstallProgressNotification,
  } from "../../api/contracts/events";
  import type {
    NodeEnvironment,
    NodeEnvironmentsOverview,
  } from "../../api/contracts/node";
  import { nodeEnvironmentsApi } from "../../api/node";
  import SettingsEditorDialog from "../settings/SettingsEditorDialog.svelte";
  import NodeEnvironmentCard from "./NodeEnvironmentCard.svelte";
  import NodeEnvironmentForm from "./NodeEnvironmentForm.svelte";
  import NodeInstallProgress from "./NodeInstallProgress.svelte";

  let { onCancel }: { onCancel: () => void } = $props();
  let overview = $state<NodeEnvironmentsOverview | null>(null);
  let draft = $state<NodeEnvironment | "new" | null>(null);
  let busy = $state(false);
  let ready = $state(false);
  let error = $state<string | null>(null);
  let loadError = $state<string | null>(null);
  let progress = $state<NodeInstallProgressNotification[]>([]);
  let defaultEnvironment = $derived(
    overview?.items.find((item) => item.id === overview?.defaultId),
  );
  let disposed = false;
  let refreshSequence = 0;
  let activeRequestId: number | undefined;

  function message(caught: unknown) {
    return caught instanceof Error ? caught.message : String(caught);
  }

  async function refresh() {
    const sequence = ++refreshSequence;
    try {
      const next = await nodeEnvironmentsApi.list();
      if (disposed || sequence !== refreshSequence) return;
      overview = next;
      loadError = null;
    } catch (caught) {
      if (!disposed && sequence === refreshSequence)
        loadError = message(caught);
    }
  }

  onMount(() => {
    const listeners: Unsubscribe[] = [];
    async function listen<T>(topic: string, handler: (payload: T) => void) {
      const unsubscribe = await subscribe<T>(topic, (event) => {
        if (!disposed) handler(event.payload);
      });
      if (disposed) unsubscribe();
      else listeners.push(unsubscribe);
    }
    void (async () => {
      try {
        // Subscribe before the first query, including progress and reconnects.
        await listen<DataChangedNotification>(DATA_CHANGED_EVENT, (event) => {
          if (event.entityKind === "node_environments") void refresh();
        });
        await listen(CONNECTION_RESTORED_EVENT, () => {
          void refresh();
        });
        await listen<NodeInstallProgressNotification>(
          "sidecar://node-install-progress",
          (event) => {
            if (event.requestId !== activeRequestId) return;
            const previous = progress.at(-1);
            progress = [
              ...(previous?.stage === "downloading" &&
              event.stage === "downloading"
                ? progress.slice(0, -1)
                : progress),
              event,
            ].slice(-50);
          },
        );
        if (disposed) return;
        ready = true;
        await refresh();
      } catch (caught) {
        if (!disposed) loadError = message(caught);
      }
    })();
    return () => {
      disposed = true;
      listeners.forEach((unsubscribe) => unsubscribe());
    };
  });

  async function mutate(action: () => Promise<void>): Promise<boolean> {
    if (busy || !ready) return false;
    busy = true;
    error = null;
    try {
      await action();
      await refresh();
      return true;
    } catch (caught) {
      error = message(caught);
      return false;
    } finally {
      busy = false;
    }
  }

  function back() {
    draft = null;
    error = null;
    progress = [];
    activeRequestId = undefined;
  }

  async function save(value: {
    id?: string;
    name: string;
    mode: "existing" | "install";
    path: string;
  }) {
    progress = [];
    const succeeded = await mutate(async () => {
      if (value.mode === "install") {
        activeRequestId = Date.now() * 1000 + Math.floor(Math.random() * 1000);
        await nodeEnvironmentsApi.install({
          requestId: activeRequestId,
          name: value.name,
          targetDirectory: value.path,
        });
      } else {
        await nodeEnvironmentsApi.save({
          id: value.id,
          name: value.name,
          path: value.path,
        });
      }
    });
    activeRequestId = undefined;
    if (succeeded) draft = null;
  }
</script>

<SettingsEditorDialog
  ariaLabel="Manage Node.js environments"
  title={draft
    ? draft === "new"
      ? "Add Node.js environment"
      : "Edit Node.js environment"
    : "Node.js environments"}
  subtitle="Select the default environment used to start Node.js MCP servers."
  saving={busy}
  {onCancel}
  onBack={draft ? back : undefined}
>
  {#snippet icon()}<Terminal size={16} aria-hidden="true" />{/snippet}
  <div class="min-h-0 overflow-y-auto text-xs">
    {#if loadError || error}
      <div
        role="alert"
        class="mx-4 mt-4 break-words rounded border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-rose-400"
      >
        {error ?? loadError}
      </div>
    {/if}
    {#if draft && overview}
      {#key draft === "new" ? "new" : draft.id}
        <NodeEnvironmentForm
          environment={draft === "new" ? undefined : draft}
          defaultInstallDirectory={overview.defaultInstallDirectory}
          {busy}
          onSubmit={(value) => void save(value)}
        />
      {/key}
    {:else if overview}
      <div class="space-y-3 px-4 py-4">
        {#if !defaultEnvironment || !defaultEnvironment.available}
          <div
            class="rounded border border-amber-500/30 bg-amber-500/10 px-3 py-2 leading-5 text-amber-400"
          >
            {defaultEnvironment
              ? "The default environment is unavailable. Select a valid default environment."
              : "No default environment selected. Add an environment, then explicitly set a default before using Node.js MCP servers."}
          </div>
        {/if}
        {#each overview.items as environment (environment.id)}
          <NodeEnvironmentCard
            {environment}
            isDefault={environment.id === overview.defaultId}
            {busy}
            onDefault={() =>
              void mutate(() => nodeEnvironmentsApi.setDefault(environment.id))}
            onEdit={() => {
              draft = environment;
              error = null;
              progress = [];
            }}
            onRemove={() =>
              void mutate(() => nodeEnvironmentsApi.remove(environment.id))}
          />
        {:else}
          <p class="py-4 text-center text-zinc-500">
            No Node.js environments added.
          </p>
        {/each}
        <p class="text-[11px] leading-5 text-zinc-500">
          Changes apply to newly started MCP processes. Removing an entry keeps
          its installation files.
        </p>
      </div>
    {:else if !loadError}
      <div class="flex items-center gap-2 px-4 py-6 text-zinc-500">
        <LoaderCircle size={14} class="animate-spin" /> Loading environments...
      </div>
    {/if}
    <NodeInstallProgress events={progress} />
  </div>
  {#if !draft}
    <div class="flex justify-end gap-2 border-t border-zinc-800 px-4 py-3">
      <button
        type="button"
        disabled={busy || !ready}
        class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
        onclick={() => void refresh()}>Refresh</button
      >
      <button
        type="button"
        disabled={busy || !ready || !overview}
        class="flex items-center gap-1 rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
        onclick={() => {
          draft = "new";
          error = null;
          progress = [];
        }}
      >
        <Plus size={13} aria-hidden="true" /> Add environment
      </button>
    </div>
  {/if}
</SettingsEditorDialog>
