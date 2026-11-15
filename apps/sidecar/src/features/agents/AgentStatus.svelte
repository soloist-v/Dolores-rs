<script lang="ts">
  import type { AgentOverviewEntry } from "../../api/contracts/agents";
  import { activityLabel } from "./presentation";
  let { entry }: { entry: AgentOverviewEntry } = $props();
  const activity = $derived(entry.agent.activity);
  const active = $derived(!["idle", "closed"].includes(activity));
</script>

<span
  class="agent-status inline-flex flex-wrap items-center gap-1 text-[11px]"
  data-activity={activity}
>
  <span class={active ? "text-emerald-500" : "opacity-60"}
    >{activityLabel(activity)}</span
  >
  {#if entry.lastRun?.resolution}<span class="opacity-50"
      >· {entry.lastRun.resolution.kind}</span
    >{/if}
</span>
