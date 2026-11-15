<script lang="ts">
  import type { InstallJob } from "../../api/contracts/installations";
  let {
    jobs,
    selected,
    busy,
    onSelect,
    onCancel,
    onVerify,
    onAbandon,
  }: {
    jobs: InstallJob[];
    selected: InstallJob | null;
    busy: boolean;
    onSelect: (id: string) => void;
    onCancel: (id: string) => void;
    onVerify: (id: string) => void;
    onAbandon: (id: string) => void;
  } = $props();
</script>

<div class="space-y-2 text-xs">
  {#each jobs as summary (summary.id)}
    {@const job = selected?.id === summary.id ? selected : summary}
    {@const active = job.state === "queued" || job.state === "running"}
    {@const recoverable = [
      "waiting_for_user",
      "needs_attention",
      "cancelled",
    ].includes(job.state)}
    <div class="space-y-2 rounded-lg border border-zinc-800 p-3">
      <button
        type="button"
        class="flex w-full flex-wrap justify-between gap-2 text-left"
        onclick={() => onSelect(job.id)}
        ><span class="font-medium text-zinc-200"
          >{job.plan.package.manifest.name}</span
        ><span
          class={job.state === "succeeded"
            ? "text-emerald-500"
            : "text-zinc-500"}>{job.state.replaceAll("_", " ")}</span
        ></button
      >
      <p class="whitespace-pre-wrap break-words text-zinc-400">{job.message}</p>
      <div class="flex gap-3">
        {#if active}<button
            type="button"
            disabled={busy}
            class="text-amber-500"
            onclick={() => onCancel(job.id)}>Cancel</button
          >{/if}
        {#if recoverable}
          <button
            type="button"
            disabled={busy}
            class="text-sky-400"
            onclick={() => onVerify(job.id)}
            >Verify existing installation</button
          >
          <button
            type="button"
            disabled={busy}
            class="text-zinc-400"
            onclick={() => onAbandon(job.id)}>Abandon and release keys</button
          >
        {/if}
        <button
          type="button"
          class="text-zinc-500"
          onclick={() => onSelect(job.id)}
          >{selected?.id === job.id ? "Hide log" : "View log"}</button
        >
      </div>
      {#if selected?.id === job.id}<pre
          class="installation-log max-h-64 overflow-auto whitespace-pre-wrap break-all rounded bg-zinc-950 p-2 font-mono text-[11px] text-zinc-400">{selected.log ||
            "No output yet."}</pre>{/if}
    </div>
  {:else}<p class="py-5 text-center text-zinc-500">
      No installation jobs.
    </p>{/each}
</div>
