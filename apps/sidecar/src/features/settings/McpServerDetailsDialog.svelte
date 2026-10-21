<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { McpServerSettings } from "../../api/contracts/settings";
  import type { McpServerTestState } from "../../api/contracts/settings";

  import { mcpServerRequestFromSettings } from "./utils";
  import { errorMessage } from "../../lib/format";
  import SettingsEditorDialog from "./SettingsEditorDialog.svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { FlaskConical } from "@lucide/svelte";
  import { Eye } from "@lucide/svelte";
  import McpServerTestResult from "./McpServerTestResult.svelte";
  import McpServerDetails from "./McpServerDetails.svelte";
  import { api } from "../../api/operations";

  let {
    onCancel,
    server,
  }: {
    onCancel: () => void;
    server: McpServerSettings;
  } = $props();

  let testState = $state<McpServerTestState | null>(null);
  const setTestState = (update: StateUpdate<typeof testState>) => {
    testState = applyStateUpdate(testState, update);
  };

  let testing = $derived(testState?.status === "testing");

  async function testMcpServer() {
    setTestState({ status: "testing", toolNames: [], error: null });
    try {
      const tools = await api.testMcpServer({
        request: mcpServerRequestFromSettings(server),
      });
      setTestState({
        status: "success",
        toolNames: tools.map((tool) => tool.name),
        error: null,
      });
    } catch (caught) {
      setTestState({
        status: "error",
        toolNames: [],
        error: errorMessage(caught),
      });
    }
  }
</script>

<SettingsEditorDialog
  ariaLabel={`MCP server details for ${server.name}`}
  {onCancel}
  saving={testing}
  subtitle={server.details || "MCP server configuration"}
  title={server.name}
  >{#snippet headerActions()}<button
      type="button"
      disabled={testing}
      class="flex items-center gap-1.5 rounded border border-sky-500/40 px-2.5 py-1.5 text-xs text-sky-200 hover:bg-sky-500/10 disabled:opacity-50"
      onclick={() => void testMcpServer()}
    >
      {#if testing}<LoaderCircle
          size={13}
          class="animate-spin"
          aria-hidden="true"
        ></LoaderCircle>{:else}<FlaskConical size={13} aria-hidden="true"
        ></FlaskConical>{/if}

      {#if testState}{"Test again"}{:else}{"Test server"}{/if}
    </button>{/snippet}{#snippet icon()}<Eye size={16} aria-hidden="true"
    ></Eye>{/snippet}
  <div class="min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-4 text-xs">
    <McpServerTestResult state={testState}></McpServerTestResult>

    <McpServerDetails {server}></McpServerDetails>
  </div>

  <div class="flex justify-end border-t border-zinc-800 px-4 py-3">
    <button
      type="button"
      class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800"
      onclick={onCancel}>Close</button
    >
  </div>
</SettingsEditorDialog>
