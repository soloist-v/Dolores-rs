<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { NodeRuntime } from "../../api/contracts/settings";
  import type { NodeInstallProgressNotification } from "../../api/contracts/events";
  import { errorMessage } from "../../lib/format";
  import SettingsEditorDialog from "../settings/SettingsEditorDialog.svelte";
  import { Terminal } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { styleString } from "../../lib/dom";
  import { onMount } from "svelte";
  import { api } from "../../api/operations";
  import { subscribe } from "../../api/client";

  let { onCancel }: { onCancel: () => void } = $props();

  let runtime = $state<NodeRuntime | null>(null);
  const setRuntime = (update: StateUpdate<typeof runtime>) => {
    runtime = applyStateUpdate(runtime, update);
  };

  let loading = $state(true);
  const setLoading = (update: StateUpdate<typeof loading>) => {
    loading = applyStateUpdate(loading, update);
  };

  let installing = $state(false);
  const setInstalling = (update: StateUpdate<typeof installing>) => {
    installing = applyStateUpdate(installing, update);
  };

  let progressEvents = $state<NodeInstallProgressNotification[]>([]);
  const setProgressEvents = (update: StateUpdate<typeof progressEvents>) => {
    progressEvents = applyStateUpdate(progressEvents, update);
  };

  let error = $state<string | null>(null);
  const setError = (update: StateUpdate<typeof error>) => {
    error = applyStateUpdate(error, update);
  };

  let requestSequence = { current: 0 };

  let activeRequestIdRef: { current: number | null } = { current: null };

  async function detectRuntime() {
    setLoading(true);
    setError(null);
    try {
      setRuntime(await api.detectNodeRuntime());
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setLoading(false);
    }
  }

  onMount(() => {
    void detectRuntime();
    let disposed = false;
    const unlisten = subscribe<NodeInstallProgressNotification>(
      "sidecar://node-install-progress",
      (event) => {
        if (
          disposed ||
          event.payload.requestId !== activeRequestIdRef.current
        ) {
          return;
        }
        setProgressEvents((current) => {
          const previous = current[current.length - 1];
          if (
            previous?.stage === "downloading" &&
            event.payload.stage === "downloading"
          ) {
            return [...current.slice(0, -1), event.payload];
          }
          return [...current, event.payload].slice(-50);
        });
      },
    );
    return () => {
      disposed = true;
      unlisten.then((dispose) => dispose()).catch(() => {});
    };
  });

  async function installRuntime() {
    requestSequence.current += 1;
    const requestId = requestSequence.current;
    activeRequestIdRef.current = requestId;
    setInstalling(true);
    setProgressEvents([
      {
        requestId,
        stage: "resolving_version",
        message: "Preparing Node.js installation",
      },
    ]);
    setError(null);
    try {
      const installed = await api.installNodeRuntime({
        request: { requestId },
      });
      setRuntime(installed);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setInstalling(false);
      await detectRuntime();
    }
  }

  let progress = $derived(progressEvents[progressEvents.length - 1] ?? null);

  let progressPercent = $derived(
    progress?.totalBytes && progress.totalBytes > 0
      ? Math.min(
          100,
          Math.round(
            ((progress.downloadedBytes ?? 0) * 100) / progress.totalBytes,
          ),
        )
      : null,
  );
</script>

<SettingsEditorDialog
  ariaLabel="Manage Node.js runtime"
  {onCancel}
  saving={installing}
  subtitle="Dolores uses this runtime when an MCP server needs node or npx."
  title="Node.js runtime"
  >{#snippet icon()}<Terminal size={16} aria-hidden="true"></Terminal>{/snippet}
  <div class="space-y-3 overflow-y-auto px-4 py-4 text-xs">
    {#if loading}<div class="flex items-center gap-2 text-zinc-500">
        <LoaderCircle size={14} class="animate-spin" aria-hidden="true"
        ></LoaderCircle>
        Detecting Node.js and npx...
      </div>{:else}{#if runtime}<div
          class="rounded border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-emerald-200"
        >
          <div class="font-medium">
            Node.js
            {runtime.version}
            · npx
            {runtime.npxVersion}
          </div>

          <div class="mt-1 text-[11px] text-emerald-300/80">
            {#if runtime.source === "managed"}{"Managed by Dolores"}{:else}{"Detected from system PATH"}{/if}
          </div>

          <div
            class="mt-2 space-y-0.5 break-all font-mono text-[10px] text-emerald-300/70"
          >
            <div>
              node:
              {runtime.nodePath}
            </div>

            <div>
              npx:
              {runtime.npxPath}
            </div>
          </div>
        </div>{:else}<div
          class="rounded border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-amber-200"
        >
          Node.js or npx was not found. Install the latest Node.js runtime for
          MCP servers.
        </div>{/if}{/if}

    {#if installing && progress}<div
        class="rounded border border-sky-500/30 bg-sky-500/10 px-3 py-2 text-sky-200"
      >
        <div class="flex items-center gap-2">
          <LoaderCircle size={14} class="animate-spin" aria-hidden="true"
          ></LoaderCircle>

          <span>{progress.message}</span>
        </div>

        {#if progressPercent != null}<div
            class="mt-2 h-1.5 overflow-hidden rounded-full bg-sky-950/40"
          >
            <div
              class="h-full rounded-full bg-sky-400 transition-[width]"
              style={styleString({ width: `${progressPercent}%` })}
            ></div>
          </div>{/if}
      </div>{/if}

    {#if progressEvents.length > 0}<div
        class="node-install-log rounded border border-zinc-800"
      >
        <div
          class="border-b border-zinc-800 px-3 py-2 text-[11px] font-medium uppercase tracking-wide text-zinc-500"
        >
          Installation log
        </div>

        <ol
          class="max-h-36 space-y-1 overflow-y-auto px-3 py-2 font-mono text-[10px] leading-5 text-zinc-400"
        >
          {#each progressEvents as event, index (`${event.stage}:${index}`)}<li
              class="flex gap-2"
            >
              <span
                class={event.stage === "failed"
                  ? "text-rose-400"
                  : event.stage === "completed"
                    ? "text-emerald-400"
                    : "text-sky-400"}
              >
                {#if event.stage === "failed"}{"×"}{:else}{#if event.stage === "completed"}{"✓"}{:else}{"›"}{/if}{/if}
              </span>

              <span class="min-w-0 break-words">{event.message}</span>
            </li>{/each}
        </ol>
      </div>{/if}

    {#if error}<div
        class="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-2 text-xs leading-5 text-rose-200"
      >
        {error}
      </div>{/if}

    <div class="text-[11px] leading-5 text-zinc-500">
      The installer downloads Node.js from the official Node.js distribution
      mirror and keeps it inside Dolores&apos; data directory. It does not
      modify your system PATH.
    </div>
  </div>

  <div
    class="flex flex-wrap justify-end gap-2 border-t border-zinc-800 px-4 py-3"
  >
    <button
      type="button"
      disabled={installing || loading}
      class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
      onclick={() => void detectRuntime()}>Detect again</button
    >

    <button
      type="button"
      disabled={installing}
      class="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
      onclick={() => void installRuntime()}
    >
      {#if installing}{"Installing..."}{:else}{"Install latest Node.js"}{/if}
    </button>
  </div>
</SettingsEditorDialog>
