<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SaveMcpServerRequest } from "../../api/contracts/settings";
  import type { McpServerSettings } from "../../api/contracts/settings";
  import SettingsEditorDialog from "./SettingsEditorDialog.svelte";
  import { Terminal } from "@lucide/svelte";
  import McpServerForm from "./McpServerForm.svelte";

  let {
    onCancel,
    onDelete,
    onSave,
    saving,
    server,
  }: {
    onCancel: () => void;
    onDelete?: () => void;
    onSave: (request: SaveMcpServerRequest) => void;
    saving: boolean;
    server?: McpServerSettings;
  } = $props();

  let editing = $derived(Boolean(server));

  let testing = $state(false);
  const setTesting = (update: StateUpdate<typeof testing>) => {
    testing = applyStateUpdate(testing, update);
  };
</script>

<SettingsEditorDialog
  ariaLabel={editing ? "Edit MCP server" : "Add MCP server"}
  {onCancel}
  saving={saving || testing}
  subtitle="Configure a local command or remote MCP endpoint."
  title={editing ? "Edit MCP server" : "Add MCP server"}
  >{#snippet icon()}<Terminal size={16} aria-hidden="true"></Terminal>{/snippet}
  <McpServerForm
    dialog
    {onCancel}
    {onDelete}
    {onSave}
    onTestingChange={setTesting}
    {saving}
    {server}
  ></McpServerForm>
</SettingsEditorDialog>
