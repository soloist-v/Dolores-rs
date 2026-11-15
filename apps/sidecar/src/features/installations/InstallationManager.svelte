<script lang="ts">
  import { onMount } from "svelte";
  import { installationsApi as api } from "../../api/installations";
  import { subscribe, type Unsubscribe } from "../../api/client";
  import {
    DATA_CHANGED_EVENT,
    CONNECTION_RESTORED_EVENT,
  } from "../../api/events";
  import type { DataChangedNotification } from "../../api/contracts/events";
  import type {
    InstallationOverview,
    InstallerPackage,
    InstallPlan,
    InstallJob,
    InstalledResource,
    RuntimeKind,
  } from "../../api/contracts/installations";
  import EnvironmentForm from "./EnvironmentForm.svelte";
  import InstallerForm from "./InstallerForm.svelte";
  import ResourceList from "./ResourceList.svelte";
  import InstallerList from "./InstallerList.svelte";
  import InstallJobs from "./InstallJobs.svelte";

  let overview = $state<InstallationOverview | null>(null);
  let tab = $state<"resources" | "installers" | "jobs">("resources");
  let busy = $state(false);
  let error = $state("");
  let loadError = $state("");
  let adopting = $state(false);
  let installer = $state<InstallerPackage | null>(null);
  let plan = $state<InstallPlan | null>(null);
  let selectedJob = $state<InstallJob | null>(null);
  let disposed = false;
  let refreshTask: Promise<void> | undefined;
  let refreshAgain = false;

  const message = (error: unknown) =>
    error instanceof Error ? error.message : String(error);

  function refresh(): Promise<void> {
    refreshAgain = true;
    if (refreshTask) return refreshTask;
    refreshTask = (async () => {
      try {
        do {
          refreshAgain = false;
          const next = await api.overview();
          if (disposed) return;
          overview = next;
          loadError = "";
          const id = selectedJob?.id;
          if (id) {
            const job = await api.job(id);
            if (!disposed && selectedJob?.id === id) selectedJob = job;
          }
        } while (refreshAgain && !disposed);
      } catch (error) {
        if (!disposed) loadError = message(error);
      } finally {
        refreshTask = undefined;
      }
    })();
    return refreshTask;
  }

  onMount(() => {
    const listeners: Unsubscribe[] = [];
    void (async () => {
      for (const topic of [DATA_CHANGED_EVENT, CONNECTION_RESTORED_EVENT]) {
        const unsubscribe = await subscribe<DataChangedNotification>(
          topic,
          (event) => {
            if (
              !disposed &&
              (topic === CONNECTION_RESTORED_EVENT ||
                event.payload.entityKind === "installation")
            )
              void refresh();
          },
        );
        if (disposed) {
          unsubscribe();
          return;
        }
        listeners.push(unsubscribe);
      }
      // Transport waits for WebSocket ready; listeners exist before the initial query.
      await refresh();
    })().catch((error) => {
      if (!disposed) loadError = message(error);
    });
    return () => {
      disposed = true;
      for (const unsubscribe of listeners) unsubscribe();
    };
  });

  async function act(action: () => Promise<unknown>) {
    if (busy) return;
    busy = true;
    error = "";
    try {
      await action();
      if (!disposed) await refresh();
    } catch (caught) {
      if (!disposed) error = message(caught);
    } finally {
      if (!disposed) busy = false;
    }
  }

  function removeResource(resource: InstalledResource) {
    if (
      window.confirm(
        `Remove "${resource.name}" from managed resources? Installation files will be kept. Its default selection, if any, will be cleared.`,
      )
    )
      void act(() => api.removeResource(resource.id));
  }

  function removeInstaller(installer: InstallerPackage) {
    if (
      window.confirm(
        `Remove installer "${installer.manifest.name}"? Existing resources and installation jobs will be kept.`,
      )
    )
      void act(() => api.removeInstaller(installer.digest));
  }

  async function selectJob(id: string) {
    if (selectedJob?.id === id) {
      selectedJob = null;
      return;
    }
    void act(async () => {
      selectedJob = await api.job(id);
    });
  }

  async function importFile(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (file)
      await act(async () => {
        await api.import(file);
        tab = "installers";
      });
  }
</script>

<div class="min-w-0 space-y-4 text-zinc-300" aria-busy={busy}>
  <div class="flex flex-wrap items-center gap-2 text-xs">
    {#each ["resources", "installers", "jobs"] as item}
      <button
        type="button"
        aria-pressed={tab === item}
        class={`rounded border px-3 py-2 capitalize ${tab === item ? "border-sky-600 text-sky-400" : "border-zinc-800 text-zinc-500"}`}
        onclick={() => {
          tab = item as typeof tab;
          installer = null;
          plan = null;
          adopting = false;
        }}>{item}</button
      >
    {/each}
  </div>
  {#if error}<p
      role="alert"
      class="whitespace-pre-wrap break-words text-xs text-rose-400"
    >
      {error}
    </p>{/if}
  {#if loadError}<div role="alert" class="text-xs text-rose-400">
      {loadError}
      <button type="button" class="underline" onclick={() => void refresh()}
        >Retry</button
      >
    </div>{/if}
  {#if overview}
    <p class="text-[11px] text-zinc-500">
      Connected host: {overview.platform}. Installations continue when this
      panel is closed.
    </p>
    {#if tab === "resources"}
      <div class="flex flex-wrap gap-2 text-xs">
        <button
          type="button"
          disabled={busy}
          class="rounded border border-zinc-700 px-3 py-2"
          onclick={() => (adopting = !adopting)}
          >Add existing environment</button
        >
        <button
          type="button"
          class="rounded border border-zinc-700 px-3 py-2"
          onclick={() => (tab = "installers")}>Install new resource</button
        >
      </div>
      {#if adopting}<EnvironmentForm
          {busy}
          onCancel={() => (adopting = false)}
          onSubmit={(runtime, name, path) =>
            void act(async () => {
              await api.adopt(runtime, name, path);
              adopting = false;
            })}
        />{/if}
      <ResourceList
        bundled={overview.bundledRuntimes}
        resources={overview.resources}
        defaults={overview.defaults}
        {busy}
        onDefault={(runtime: RuntimeKind, id: string) =>
          void act(() => api.setDefault(runtime, id))}
        onRemove={removeResource}
        onRename={(id, name) => void act(() => api.renameResource(id, name))}
      />
    {:else if tab === "installers"}
      <label
        class={`inline-flex cursor-pointer rounded border border-zinc-700 px-3 py-2 text-xs ${busy ? "opacity-50" : ""}`}
        >Import ZIP / tar.gz
        <input
          type="file"
          accept=".zip,.gz,.tgz"
          class="sr-only"
          disabled={busy}
          onchange={(event) => void importFile(event)}
        />
      </label>
      {#if installer}
        {#key installer.digest}<InstallerForm
            {installer}
            {plan}
            {busy}
            onCancel={() => {
              installer = null;
              plan = null;
            }}
            onPlan={(inputs) =>
              void act(async () => {
                plan = await api.plan(installer!.digest, inputs);
              })}
            onStart={(plan) =>
              void act(async () => {
                selectedJob = await api.start(plan.id);
                installer = null;
                tab = "jobs";
              })}
          />{/key}
      {:else}
        <InstallerList
          packages={overview.packages}
          platform={overview.platform}
          icons={overview.icons}
          {busy}
          onInstall={(value) => {
            installer = value;
            plan = null;
          }}
          onRemove={removeInstaller}
        />
      {/if}
    {:else}
      <InstallJobs
        jobs={overview.jobs}
        selected={selectedJob}
        {busy}
        onSelect={(id) => void selectJob(id)}
        onCancel={(id) => void act(() => api.cancel(id))}
        onVerify={(id) =>
          void act(async () => {
            selectedJob = await api.verify(id);
          })}
        onAbandon={(id) => {
          if (
            window.confirm(
              "Release this job's reserved resource keys? Installation files will remain and may require cleanup before reinstalling.",
            )
          )
            void act(() => api.abandon(id));
        }}
      />
    {/if}
  {:else if !loadError}<p class="py-6 text-center text-xs text-zinc-500">
      Loading environments and installers…
    </p>{/if}
</div>
