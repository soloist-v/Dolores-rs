<script lang="ts">
  import {
    Circle,
    LoaderCircle,
    CheckCircle2,
    CircleAlert,
    CirclePause,
    OctagonMinus,
    CircleHelp,
  } from "@lucide/svelte";
  import { statusLabels } from "./utils";
  import { statusIconClasses } from "./utils";
  import { agentLiveLabels } from "./utils";
  import { agentLiveIconClasses } from "./utils";
  import type { AgentLiveStatus } from "../../api/contracts/sessions";
  import type { SessionStatus } from "../../api/contracts/sessions";
  let {
    agentLiveStatus,
    status,
  }: { agentLiveStatus: AgentLiveStatus; status: SessionStatus } = $props();
  const icons = {
    ready: Circle,
    running: LoaderCircle,
    completed: CheckCircle2,
    error: CircleAlert,
    stopped: CirclePause,
    interrupted: CirclePause,
    shutdown: OctagonMinus,
    runtime_stopped: OctagonMinus,
    unknown: CircleHelp,
  };
  let Icon = $derived(icons[status] ?? CircleHelp);
  let label = $derived(
    `${statusLabels[status]} · ${agentLiveLabels[agentLiveStatus]}`,
  );
</script>

<span
  class={`grid size-7 shrink-0 place-items-center rounded-full ${statusIconClasses[status]} ${agentLiveIconClasses[agentLiveStatus]}`}
  title={label}
  aria-label={label}
>
  <Icon
    size={16}
    strokeWidth={2.2}
    aria-hidden="true"
    class={status === "running" ? "animate-spin" : ""}
  />
</span>
