<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { McpServerSettings } from "../../api/contracts/settings";
  import SettingsCheckbox from "./SettingsCheckbox.svelte";
  import McpServerIcon from "./McpServerIcon.svelte";
  import IconButton from "../shared/IconButton.svelte";
  import { Eye } from "@lucide/svelte";
  import { Edit3 } from "@lucide/svelte";
  import McpServerDetailsDialog from "./McpServerDetailsDialog.svelte";

  let {
    onEdit,
    saving,
    server,
    setMcpServerEnabled,
  }: {
    onEdit: (server: McpServerSettings) => void;
    saving: boolean;
    server: McpServerSettings;
    setMcpServerEnabled: (server: McpServerSettings, enabled: boolean) => void;
  } = $props();

  let detailsOpen = $state(false);
  const setDetailsOpen = (update: StateUpdate<typeof detailsOpen>) => {
    detailsOpen = applyStateUpdate(detailsOpen, update);
  };
</script>

<div
  class="rounded border border-zinc-800 bg-zinc-950/60 p-2 hover:bg-zinc-900/60"
>
  <div class="flex items-start gap-2">
    <div class="mt-1 shrink-0">
      <SettingsCheckbox
        checked={server.enabled}
        disabled={saving}
        hideLabel
        label="Enabled"
        onChange={(checked) => setMcpServerEnabled(server, checked)}
      ></SettingsCheckbox>
    </div>

    <McpServerIcon iconDataUrl={server.iconDataUrl}></McpServerIcon>

    <div class="min-w-0 flex-1">
      <div class="flex min-w-0 items-center gap-2">
        <div class="truncate text-sm font-medium text-zinc-100">
          {server.name}
        </div>

        <span
          class="rounded border border-zinc-700 px-1.5 py-0.5 text-[11px] text-zinc-300"
        >
          {server.transport}
        </span>

        {#if !server.enabled}<span
            class="rounded border border-amber-500/40 bg-amber-500/10 px-1.5 py-0.5 text-[11px] text-amber-200"
            >Disabled</span
          >{/if}
      </div>

      {#if server.description}<div
          class="mt-1 truncate text-xs text-zinc-500"
          title={server.description}
        >
          {server.description}
        </div>{/if}
    </div>

    <IconButton
      label={`View MCP server details for ${server.name}`}
      onClick={() => setDetailsOpen(true)}
    >
      <Eye size={13} aria-hidden="true"></Eye>
    </IconButton>

    <IconButton label="Edit MCP server" onClick={() => onEdit(server)}>
      <Edit3 size={13} aria-hidden="true"></Edit3>
    </IconButton>
  </div>
</div>

{#if detailsOpen}<McpServerDetailsDialog
    {server}
    onCancel={() => setDetailsOpen(false)}
  ></McpServerDetailsDialog>{/if}
