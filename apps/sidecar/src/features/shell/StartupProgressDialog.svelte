<script lang="ts">
  import { dialogFocus } from "../../lib/dom";
  import type { StartupProgress } from "../../app/startupProgress";
  import { LoaderCircle } from "@lucide/svelte";
  import StartupProgressStep from "./StartupProgressStep.svelte";

  let { progress }: { progress: StartupProgress } = $props();

  let sessionReady = $derived(progress.phase !== "creating");

  let mcpConnecting = $derived(progress.phase === "connecting");

  let mcpFetchingTools = $derived(progress.phase === "fetching_tools");

  let mcpConnected = $derived(
    progress.phase === "connected" || progress.phase === "fetched_tools",
  );

  let mcpFailed = $derived(progress.phase === "error");

  let serverSuffix = $derived(
    progress.serverName ? `: ${progress.serverName}` : "",
  );

  let title = $derived(
    progress.phase === "creating"
      ? "Preparing session"
      : mcpConnecting
        ? `Connecting MCP service${serverSuffix}`
        : mcpFetchingTools
          ? `Discovering MCP tools${serverSuffix}`
          : mcpConnected
            ? "Starting agent"
            : "Starting with limited MCP access",
  );
</script>

<div
  class="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center px-5"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-labelledby="startup-progress-title"
>
  <div
    class="startup-progress-dialog w-full max-w-sm rounded-xl border p-4 shadow-2xl backdrop-blur"
  >
    <div class="flex items-center gap-3">
      <div
        class="startup-progress-spinner grid size-9 shrink-0 place-items-center rounded-full"
      >
        <LoaderCircle size={19} class="animate-spin" aria-hidden="true"
        ></LoaderCircle>
      </div>

      <div class="min-w-0">
        <div id="startup-progress-title" class="text-sm font-medium">
          {title}
        </div>

        <div class="mt-0.5 text-xs text-zinc-400">
          Please wait while Dolores prepares this run.
        </div>
      </div>
    </div>

    <div class="mt-4 space-y-2 text-xs">
      <StartupProgressStep
        active={!sessionReady}
        complete={sessionReady}
        label="Create or restore session"
      ></StartupProgressStep>

      <StartupProgressStep
        active={mcpConnecting || mcpFetchingTools}
        complete={mcpConnected}
        error={mcpFailed}
        label={mcpFailed
          ? `MCP service unavailable${serverSuffix}`
          : mcpFetchingTools
            ? `Discover tools${serverSuffix}`
            : `Connect MCP services${serverSuffix}`}
      ></StartupProgressStep>

      <StartupProgressStep
        active={mcpConnected || mcpFailed}
        complete={false}
        label={mcpFailed ? "Continue starting agent" : "Start agent"}
      ></StartupProgressStep>
    </div>

    {#if progress.error}<div
        class="startup-progress-error mt-3 max-h-24 overflow-auto whitespace-pre-wrap break-words rounded border px-2.5 py-2 text-xs leading-5"
      >
        {progress.error}
      </div>{/if}
  </div>
</div>
