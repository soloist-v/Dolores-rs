<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { McpServerSettings } from "../../api/contracts/settings";
  import type { SaveMcpServerRequest } from "../../api/contracts/settings";
  import IconButton from "../shared/IconButton.svelte";
  import { Terminal } from "@lucide/svelte";
  import { PackageOpen } from "@lucide/svelte";
  import { Plus } from "@lucide/svelte";
  import InstallationsDialog from "../installations/InstallationsDialog.svelte";
  import McpServerDialog from "./McpServerDialog.svelte";
  import SettingsMuted from "./SettingsMuted.svelte";
  import McpServerCard from "./McpServerCard.svelte";

  let {
    deleteMcpServer,
    installMcpServer,
    mcpServers,
    saveMcpServer,
    saving,
    setMcpServerEnabled,
  }: {
    deleteMcpServer: (server: McpServerSettings) => void;
    installMcpServer: () => Promise<boolean>;
    mcpServers: McpServerSettings[];
    saveMcpServer: (request: SaveMcpServerRequest) => void;
    saving: boolean;
    setMcpServerEnabled: (server: McpServerSettings, enabled: boolean) => void;
  } = $props();

  let activeTab = $state<"installed" | "catalog">("installed");
  const setActiveTab = (update: StateUpdate<typeof activeTab>) => {
    activeTab = applyStateUpdate(activeTab, update);
  };

  let draft = $state<McpServerSettings | "new" | null>(null);
  const setDraft = (update: StateUpdate<typeof draft>) => {
    draft = applyStateUpdate(draft, update);
  };

  let installationsDialogOpen = $state(false);
  const setInstallationsDialogOpen = (
    update: StateUpdate<typeof installationsDialogOpen>,
  ) => {
    installationsDialogOpen = applyStateUpdate(installationsDialogOpen, update);
  };

  async function installPackage() {
    if (await installMcpServer()) {
      setActiveTab("installed");
    }
  }
</script>

<div class="space-y-3">
  <div class="flex min-h-8 items-center gap-2">
    <div
      class="mcp-catalog-tabs"
      role="tablist"
      aria-label="MCP server catalog"
    >
      <button
        type="button"
        id="mcp-installed-tab"
        role="tab"
        aria-selected={activeTab === "installed"}
        aria-controls="mcp-installed-panel"
        tabindex={activeTab === "installed" ? 0 : -1}
        class={`mcp-catalog-tab ${activeTab === "installed" ? "is-active" : ""}`}
        onclick={() => setActiveTab("installed")}
        >Installed (
        {mcpServers.length}
        )</button
      >

      <button
        type="button"
        id="mcp-catalog-tab"
        role="tab"
        aria-selected={activeTab === "catalog"}
        aria-controls="mcp-catalog-panel"
        tabindex={activeTab === "catalog" ? 0 : -1}
        class={`mcp-catalog-tab ${activeTab === "catalog" ? "is-active" : ""}`}
        onclick={() => setActiveTab("catalog")}>Catalog</button
      >
    </div>

    {#if activeTab === "installed"}<div class="ml-auto flex items-center gap-2">
        <IconButton
          label="Environments and installers"
          onClick={() => setInstallationsDialogOpen(true)}
        >
          <Terminal size={14} aria-hidden="true"></Terminal>
        </IconButton>

        <IconButton
          disabled={saving}
          label="Install MCP server package"
          onClick={() => void installPackage()}
        >
          <PackageOpen size={14} aria-hidden="true"></PackageOpen>
        </IconButton>

        <IconButton label="Add server" onClick={() => setDraft("new")}>
          <Plus size={14} aria-hidden="true"></Plus>
        </IconButton>
      </div>{/if}
  </div>

  {#if installationsDialogOpen}<InstallationsDialog
      onCancel={() => setInstallationsDialogOpen(false)}
    ></InstallationsDialog>{/if}

  {#if draft === "new"}<McpServerDialog
      {saving}
      onCancel={() => setDraft(null)}
      onSave={(request) => {
        saveMcpServer(request);
        setDraft(null);
      }}
    ></McpServerDialog>{:else}{#if draft}<McpServerDialog
        server={draft}
        {saving}
        onCancel={() => setDraft(null)}
        onDelete={() => {
          if (
            window.confirm(
              `Delete MCP server "${(draft as McpServerSettings).name}"?`,
            )
          ) {
            deleteMcpServer(draft as McpServerSettings);
            setDraft(null);
          }
        }}
        onSave={(request) => {
          saveMcpServer(request);
          setDraft(null);
        }}
      ></McpServerDialog>{/if}{/if}

  {#if activeTab === "installed" && mcpServers.length === 0}<div
      id="mcp-installed-panel"
      role="tabpanel"
      aria-labelledby="mcp-installed-tab"
    >
      <SettingsMuted text="No MCP servers installed"></SettingsMuted>
    </div>{:else}{#if activeTab === "installed"}<div
        id="mcp-installed-panel"
        role="tabpanel"
        aria-labelledby="mcp-installed-tab"
        class="space-y-2"
      >
        {#each mcpServers as server (server.id)}<McpServerCard
            onEdit={setDraft}
            {saving}
            {server}
            {setMcpServerEnabled}
          ></McpServerCard>{/each}
      </div>{:else}<div
        role="tabpanel"
        id="mcp-catalog-panel"
        aria-labelledby="mcp-catalog-tab"
        class="mcp-catalog-empty rounded border px-4 py-5"
      >
        <div class="flex items-start gap-3">
          <span
            class="mcp-catalog-package-icon grid size-8 shrink-0 place-items-center rounded border border-zinc-800 text-sky-300"
          >
            <PackageOpen size={16} aria-hidden="true"></PackageOpen>
          </span>

          <div class="min-w-0 flex-1">
            <div class="text-xs font-medium text-zinc-200">
              No catalog packages available
            </div>
          </div>

          <button
            type="button"
            disabled={saving}
            class="mcp-catalog-install-button shrink-0 rounded border border-sky-500/40 px-2.5 py-1.5 text-xs text-sky-200 hover:bg-sky-500/10 disabled:opacity-50"
            onclick={() => void installPackage()}>Install package</button
          >
        </div>
      </div>{/if}{/if}

  {#if activeTab === "installed"}<div
      class="text-[11px] leading-5 text-zinc-500"
    >
      Enabled servers are loaded when a session runtime starts. Restart an
      existing runtime after changing this setting.
    </div>{/if}
</div>
