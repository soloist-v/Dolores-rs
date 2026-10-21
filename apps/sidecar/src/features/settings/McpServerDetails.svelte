<script lang="ts">
  import type { McpServerSettings } from "../../api/contracts/settings";
  import SettingsField from "./SettingsField.svelte";
  import { formatAgentKindLabel } from "../chat/utils";
  import { Home } from "@lucide/svelte";

  let { server }: { server: McpServerSettings } = $props();

  let rows = $derived(
    server.transport === "streamable_http" || server.transport === "sse"
      ? [
          ["URL", server.url],
          ["Headers", server.headersJson],
          ["Bearer token", server.hasAuth ? "Configured" : "Not set"],
        ]
      : server.transport === "command"
        ? [
            ["Program", server.command],
            ["Base arguments", server.args],
            ["Working directory", server.cwd],
            ["Environment", server.envJson],
            ["Declared tools", server.commandToolsJson],
          ]
        : [
            ["Command", server.command],
            ["Arguments", server.args],
            ["Working directory", server.cwd],
            ["Environment", server.envJson],
          ],
  );
</script>

<div class="space-y-2">
  <SettingsField label="Status" value={server.enabled ? "Enabled" : "Disabled"}
  ></SettingsField>

  <SettingsField label="Transport" value={server.transport}></SettingsField>

  <SettingsField label="Version" value={server.version || "Not set"}
  ></SettingsField>

  <SettingsField label="Description" value={server.description || "Not set"}
  ></SettingsField>

  <SettingsField label="Tags" value={server.tags.join(", ") || "None"}
  ></SettingsField>

  {#each rows as [label, value] (label)}<SettingsField
      {label}
      value={value || "Not set"}
    ></SettingsField>{/each}

  <SettingsField
    label="Include tools"
    value={server.toolsInclude || "All tools"}
  ></SettingsField>

  <SettingsField label="Exclude tools" value={server.toolsExclude || "None"}
  ></SettingsField>

  <SettingsField
    label="Available to agents"
    value={server.allowedAgentKinds.map(formatAgentKindLabel).join(", ") ||
      "None"}
  ></SettingsField>

  <SettingsField
    label="Home directory"
    value={server.homeDirResolved || server.homeDir || "Not set"}
  ></SettingsField>
</div>
