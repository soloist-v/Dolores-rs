<script lang="ts">
  import type { SettingsTab } from "../../api/contracts/settings";
  import type { McpServerSettings } from "../../api/contracts/settings";
  import type { SettingsOverview } from "../../api/contracts/settings";
  import type { SaveConfigSettingsRequest } from "../../api/contracts/settings";
  import type { SaveCoreConfigRequest } from "../../api/contracts/settings";
  import type { SaveDesktopSettingsRequest } from "../../api/contracts/settings";
  import type { SaveModelRequest } from "../../api/contracts/settings";
  import type { SaveMcpServerRequest } from "../../api/contracts/settings";
  import type { SaveProviderRequest } from "../../api/contracts/settings";
  import EmptyState from "../shared/EmptyState.svelte";
  import { Settings } from "@lucide/svelte";
  import SettingsTabPanel from "./SettingsTabPanel.svelte";
  import DesktopSettingsEditor from "./DesktopSettingsEditor.svelte";
  import CoreConfigEditor from "./CoreConfigEditor.svelte";
  import ModelSettingsEditor from "./ModelSettingsEditor.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import McpSettingsEditor from "./McpSettingsEditor.svelte";
  import RuleEditor from "./RuleEditor.svelte";
  import InstallationManager from "../installations/InstallationManager.svelte";
  import { watch } from "../../lib/reactivity.svelte";

  let {
    activeTab,
    deleteMcpServer,
    installMcpServer,
    deleteModel,
    deleteProvider,
    deleteRule,
    overview,
    loading,
    saveConfigSettings,
    saveCoreConfig,
    saveDesktopSettings,
    saveModel,
    saveMcpServer,
    saveProvider,
    saveRule,
    saving,
    setDefaultModel,
    setMcpServerEnabled,
  }: {
    activeTab: SettingsTab;
    deleteMcpServer: (server: McpServerSettings) => void;
    installMcpServer: () => Promise<boolean>;
    deleteModel: (id: string) => Promise<boolean>;
    deleteProvider: (id: string) => Promise<boolean>;
    deleteRule: (id: number) => void;
    overview: SettingsOverview | null;
    loading: boolean;
    saveConfigSettings: (request: SaveConfigSettingsRequest) => void;
    saveCoreConfig: (request: SaveCoreConfigRequest) => Promise<void>;
    saveDesktopSettings: (request: SaveDesktopSettingsRequest) => Promise<void>;
    saveModel: (request: SaveModelRequest) => Promise<boolean>;
    saveMcpServer: (request: SaveMcpServerRequest) => void;
    saveProvider: (request: SaveProviderRequest) => Promise<boolean>;
    saveRule: (request: { id: number; rule: string }) => void;
    saving: boolean;
    setDefaultModel: (id: string) => void;
    setMcpServerEnabled: (server: McpServerSettings, enabled: boolean) => void;
  } = $props();

  let settingsPageRef: { current: HTMLElement | null } = { current: null };

  watch(
    () => [activeTab],
    () => {
      settingsPageRef.current?.scrollTo({ top: 0 });
    },
  );
</script>

{#if loading && !overview}<section
    class="min-h-0 flex-1 overflow-auto px-2 py-2"
  >
    <EmptyState text="Loading settings..."></EmptyState>
  </section>{:else}{#if !overview}<section
      class="min-h-0 flex-1 overflow-auto px-2 py-2"
    >
      <EmptyState text="Settings unavailable"></EmptyState>
    </section>{:else}<section
      bind:this={settingsPageRef.current}
      class="settings-page min-h-0 flex-1 overflow-auto px-3 py-4"
    >
      <SettingsTabPanel
        active={activeTab === "installations"}
        tab="installations"
      >
        {#if activeTab === "installations"}<InstallationManager />{/if}
      </SettingsTabPanel>
      <SettingsTabPanel active={activeTab === "desktop"} tab="desktop">
        <DesktopSettingsEditor {overview} {saveDesktopSettings}
        ></DesktopSettingsEditor>
      </SettingsTabPanel>

      <SettingsTabPanel active={activeTab === "agents"} tab="agents">
        <section class="agent-settings-group">
          <h2 class="agent-settings-title">Model for Agent</h2>

          <div class="settings-panel agent-settings-panel">
            <CoreConfigEditor
              config={overview.coreConfig}
              models={overview.models}
              {saveCoreConfig}
            ></CoreConfigEditor>
          </div>
        </section>
      </SettingsTabPanel>

      <SettingsTabPanel active={activeTab === "models"} tab="models">
        <section class="model-settings-section">
          <h2 class="sr-only">Models</h2>

          <ModelSettingsEditor
            {deleteModel}
            {deleteProvider}
            models={overview.models}
            providerTemplates={overview.providerTemplates}
            providers={overview.providers}
            {saveModel}
            {saveProvider}
            {saving}
            {setDefaultModel}
          ></ModelSettingsEditor>
        </section>
      </SettingsTabPanel>

      <SettingsTabPanel active={activeTab === "mcp"} tab="mcp">
        <SettingsSection title="MCP">
          <McpSettingsEditor
            {deleteMcpServer}
            {installMcpServer}
            mcpServers={overview.mcpServers}
            {saveMcpServer}
            {saving}
            {setMcpServerEnabled}
          ></McpSettingsEditor>
        </SettingsSection>
      </SettingsTabPanel>

      <SettingsTabPanel active={activeTab === "rules"} tab="rules">
        <SettingsSection
          title="Agent rules"
          subtitle={`${overview.rules.length} custom rules`}
        >
          <RuleEditor rules={overview.rules} {saving} {saveRule} {deleteRule}
          ></RuleEditor>
        </SettingsSection>
      </SettingsTabPanel>
    </section>{/if}{/if}
