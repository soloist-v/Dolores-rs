<script lang="ts">
  import type { NodeInstallProgressNotification } from "../../api/contracts/events";

  let { events }: { events: NodeInstallProgressNotification[] } = $props();
  let progress = $derived(events.at(-1));
  let percent = $derived(
    progress?.totalBytes
      ? Math.min(
          100,
          Math.round(
            ((progress.downloadedBytes ?? 0) * 100) / progress.totalBytes,
          ),
        )
      : null,
  );
</script>

{#if events.length}
  <div
    class="mx-4 mb-4 rounded border border-zinc-800 px-3 py-2"
    role="status"
    aria-label="Installation progress"
  >
    {#if percent !== null}
      <progress
        value={percent}
        max="100"
        class="mb-2 h-1.5 w-full accent-sky-500"
        aria-label="Download progress">{percent}%</progress
      >
    {/if}
    <ol
      class="max-h-32 space-y-1 overflow-y-auto break-words font-mono text-[10px] leading-5 text-zinc-400"
    >
      {#each events as event, index (index)}
        <li
          class:text-rose-400={event.stage === "failed"}
          class:text-emerald-400={event.stage === "completed"}
        >
          {event.message}
        </li>
      {/each}
    </ol>
  </div>
{/if}
