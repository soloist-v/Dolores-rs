<script lang="ts">
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SaveMcpServerRequest } from "../../api/contracts/settings";
  import type { McpServerSettings } from "../../api/contracts/settings";
  import type { ImportedMcpServer } from "../../app/mcpImport";
  import { normalizeMcpTransport } from "./utils";
  import { parseMcpServersImport } from "../../app/mcpImport";
  import { errorMessage } from "../../lib/format";

  import { ChevronDown } from "@lucide/svelte";
  import SettingsInput from "./SettingsInput.svelte";
  import SettingsTextarea from "./SettingsTextarea.svelte";
  import SettingsCheckbox from "./SettingsCheckbox.svelte";
  import { formatAgentKindLabel } from "../chat/utils";
  import { Save } from "@lucide/svelte";
  import SettingsFormActions from "./SettingsFormActions.svelte";
  import { api } from "../../api/operations";

  let {
    dialog = false,
    onCancel,
    onDelete,
    onSave,
    onTestingChange,
    saving,
    server,
  }: {
    dialog?: boolean;
    onCancel: () => void;
    onDelete?: () => void;
    onSave: (request: SaveMcpServerRequest) => void;
    onTestingChange?: (testing: boolean) => void;
    saving: boolean;
    server?: McpServerSettings;
  } = $props();

  let name = $state(untrack(() => server?.name ?? ""));
  const setName = (update: StateUpdate<typeof name>) => {
    name = applyStateUpdate(name, update);
  };

  let description = $state(untrack(() => server?.description ?? ""));
  const setDescription = (update: StateUpdate<typeof description>) => {
    description = applyStateUpdate(description, update);
  };

  let tags = $state(untrack(() => server?.tags.join(", ") ?? ""));
  const setTags = (update: StateUpdate<typeof tags>) => {
    tags = applyStateUpdate(tags, update);
  };

  let enabled = $state(untrack(() => server?.enabled ?? true));
  const setEnabled = (update: StateUpdate<typeof enabled>) => {
    enabled = applyStateUpdate(enabled, update);
  };

  let transport = $state(untrack(() => server?.transport ?? "stdio"));
  const setTransport = (update: StateUpdate<typeof transport>) => {
    transport = applyStateUpdate(transport, update);
  };

  let command = $state(untrack(() => server?.command ?? ""));
  const setCommand = (update: StateUpdate<typeof command>) => {
    command = applyStateUpdate(command, update);
  };

  let args = $state(untrack(() => server?.args ?? ""));
  const setArgs = (update: StateUpdate<typeof args>) => {
    args = applyStateUpdate(args, update);
  };

  let cwd = $state(untrack(() => server?.cwd ?? "${workspace}"));
  const setCwd = (update: StateUpdate<typeof cwd>) => {
    cwd = applyStateUpdate(cwd, update);
  };

  let envJson = $state(untrack(() => server?.envJson ?? "{}"));
  const setEnvJson = (update: StateUpdate<typeof envJson>) => {
    envJson = applyStateUpdate(envJson, update);
  };

  let url = $state(untrack(() => server?.url ?? ""));
  const setUrl = (update: StateUpdate<typeof url>) => {
    url = applyStateUpdate(url, update);
  };

  let headersJson = $state(untrack(() => server?.headersJson ?? "{}"));
  const setHeadersJson = (update: StateUpdate<typeof headersJson>) => {
    headersJson = applyStateUpdate(headersJson, update);
  };

  let auth = $state(untrack(() => server?.auth ?? ""));
  const setAuth = (update: StateUpdate<typeof auth>) => {
    auth = applyStateUpdate(auth, update);
  };

  let hasAuth = $state(untrack(() => server?.hasAuth ?? false));
  const setHasAuth = (update: StateUpdate<typeof hasAuth>) => {
    hasAuth = applyStateUpdate(hasAuth, update);
  };

  let timeoutMs = $state(untrack(() => server?.timeoutMs ?? "120000"));
  const setTimeoutMs = (update: StateUpdate<typeof timeoutMs>) => {
    timeoutMs = applyStateUpdate(timeoutMs, update);
  };

  let connectTimeoutMs = $state(
    untrack(() => server?.connectTimeoutMs ?? "10000"),
  );
  const setConnectTimeoutMs = (
    update: StateUpdate<typeof connectTimeoutMs>,
  ) => {
    connectTimeoutMs = applyStateUpdate(connectTimeoutMs, update);
  };

  let toolsInclude = $state(untrack(() => server?.toolsInclude ?? ""));
  const setToolsInclude = (update: StateUpdate<typeof toolsInclude>) => {
    toolsInclude = applyStateUpdate(toolsInclude, update);
  };

  let toolsExclude = $state(untrack(() => server?.toolsExclude ?? ""));
  const setToolsExclude = (update: StateUpdate<typeof toolsExclude>) => {
    toolsExclude = applyStateUpdate(toolsExclude, update);
  };

  let allowedAgentKinds = $state(
    untrack(() => server?.allowedAgentKinds ?? ["main", "sub"]),
  );
  const setAllowedAgentKinds = (
    update: StateUpdate<typeof allowedAgentKinds>,
  ) => {
    allowedAgentKinds = applyStateUpdate(allowedAgentKinds, update);
  };

  let commandToolsJson = $state(
    untrack(
      () =>
        server?.commandToolsJson ??
        JSON.stringify(
          [
            {
              name: "run",
              description: "Run the configured command",
              readonly: false,
              command_path: [],
              args: [],
              input_schema: { type: "object", properties: {} },
              input: { type: "arguments" },
              output: "raw",
              success_exit_codes: [0],
            },
          ],
          null,
          2,
        ),
    ),
  );
  const setCommandToolsJson = (
    update: StateUpdate<typeof commandToolsJson>,
  ) => {
    commandToolsJson = applyStateUpdate(commandToolsJson, update);
  };

  let testing = $state(false);
  const setTesting = (update: StateUpdate<typeof testing>) => {
    testing = applyStateUpdate(testing, update);
  };

  let testedFingerprint = $state<string | null>(null);
  const setTestedFingerprint = (
    update: StateUpdate<typeof testedFingerprint>,
  ) => {
    testedFingerprint = applyStateUpdate(testedFingerprint, update);
  };

  let testedToolNames = $state<string[]>([]);
  const setTestedToolNames = (update: StateUpdate<typeof testedToolNames>) => {
    testedToolNames = applyStateUpdate(testedToolNames, update);
  };

  let testError = $state<string | null>(null);
  const setTestError = (update: StateUpdate<typeof testError>) => {
    testError = applyStateUpdate(testError, update);
  };

  let importOpen = $state(false);
  const setImportOpen = (update: StateUpdate<typeof importOpen>) => {
    importOpen = applyStateUpdate(importOpen, update);
  };

  let importSource = $state("");
  const setImportSource = (update: StateUpdate<typeof importSource>) => {
    importSource = applyStateUpdate(importSource, update);
  };

  let importError = $state<string | null>(null);
  const setImportError = (update: StateUpdate<typeof importError>) => {
    importError = applyStateUpdate(importError, update);
  };

  let importCandidates = $state<ImportedMcpServer[]>([]);
  const setImportCandidates = (
    update: StateUpdate<typeof importCandidates>,
  ) => {
    importCandidates = applyStateUpdate(importCandidates, update);
  };

  let selectedImportIndex = $state(0);
  const setSelectedImportIndex = (
    update: StateUpdate<typeof selectedImportIndex>,
  ) => {
    selectedImportIndex = applyStateUpdate(selectedImportIndex, update);
  };

  let normalizedTransport = $derived(normalizeMcpTransport(transport));

  let request: SaveMcpServerRequest = $derived({
    id: server?.id,
    name,
    description,
    tags: tags
      .split(/[,\n]/)
      .map((tag) => tag.trim())
      .filter(Boolean),
    enabled,
    transport: normalizedTransport,
    command,
    args,
    cwd,
    envJson,
    url,
    headersJson,
    auth,
    hasAuth: hasAuth || Boolean(auth.trim()),
    timeoutMs,
    connectTimeoutMs,
    toolsInclude,
    toolsExclude,
    allowedAgentKinds,
    commandToolsJson,
  });

  let requestFingerprint = $derived(JSON.stringify(request));

  let testPassed = $derived(testedFingerprint === requestFingerprint);

  let testStale = $derived(testedFingerprint != null && !testPassed);

  function clearTestResult() {
    setTestedFingerprint(null);
    setTestedToolNames([]);
    setTestError(null);
  }

  function applyImportedServer(imported: ImportedMcpServer) {
    setName(imported.name);
    setEnabled(imported.enabled);
    setTransport(imported.transport);
    setCommand(imported.command);
    setArgs(imported.args.join("\n"));
    setCwd(imported.cwd || "${workspace}");
    setEnvJson(JSON.stringify(imported.env, null, 2));
    setUrl(imported.url);
    setHeadersJson(JSON.stringify(imported.headers, null, 2));
    setAuth(imported.auth);
    setHasAuth(Boolean(imported.auth));
    clearTestResult();
    setImportCandidates([]);
    setImportError(null);
    setImportOpen(false);
  }

  function parseImportSource() {
    try {
      const imported = parseMcpServersImport(importSource);
      setImportError(null);
      if (imported.length === 1) {
        applyImportedServer(imported[0]);
        return;
      }
      setImportCandidates(imported);
      setSelectedImportIndex(0);
    } catch (caught) {
      setImportCandidates([]);
      setImportError(errorMessage(caught));
    }
  }

  async function testServer() {
    const testedRequest = request;
    const fingerprint = requestFingerprint;
    setTesting(true);
    onTestingChange?.(true);
    clearTestResult();
    try {
      const tools = await api.testMcpServer({
        request: testedRequest,
      });
      setTestedToolNames(tools.map((tool) => tool.name));
      setTestedFingerprint(fingerprint);
    } catch (caught) {
      setTestError(errorMessage(caught));
    } finally {
      setTesting(false);
      onTestingChange?.(false);
    }
  }
</script>

{#snippet fields()}
  {#if !server}<div class="mcp-import-panel rounded border">
      <button
        type="button"
        class="mcp-import-trigger flex w-full items-center justify-between gap-3 px-3 py-2 text-left text-xs"
        onclick={() => setImportOpen((current) => !current)}
      >
        <span>Import MCP JSON</span>

        <ChevronDown
          size={14}
          class={`shrink-0 transition-transform ${importOpen ? "rotate-180" : ""}`}
          aria-hidden="true"
        ></ChevronDown>
      </button>

      {#if importOpen}<div class="mcp-import-body space-y-2 border-t p-3">
          <textarea
            class="mcp-import-textarea min-h-36 w-full resize-y rounded border px-2 py-1.5 font-mono text-xs leading-5 outline-none focus:border-sky-500"
            placeholder="Paste a JSON object containing an mcpServers map"
            value={importSource}
            oninput={(event) => {
              setImportSource(event.currentTarget.value);
              setImportCandidates([]);
              setImportError(null);
            }}></textarea>

          <div class="mcp-import-help text-[11px] leading-5">
            Import only fills the form. Commands run only when you test the
            connection.
          </div>

          {#if importError}<div
              class="rounded border border-rose-500/35 bg-rose-500/10 px-2.5 py-2 text-xs leading-5 text-rose-200"
            >
              {importError}
            </div>{/if}

          {#if importCandidates.length > 1}<label class="block">
              <div class="text-[11px] uppercase tracking-wide text-zinc-500">
                Select server
              </div>

              <select
                class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
                value={selectedImportIndex}
                onchange={(event) =>
                  setSelectedImportIndex(Number(event.currentTarget.value))}
              >
                {#each importCandidates as candidate, index (`${candidate.name}:${index}`)}<option
                    value={index}
                  >
                    {candidate.name}
                  </option>{/each}
              </select>
            </label>{/if}

          <div class="flex flex-wrap justify-end gap-2">
            {#if importCandidates.length > 1}<button
                type="button"
                class="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400"
                onclick={() =>
                  applyImportedServer(importCandidates[selectedImportIndex])}
                >Use selected server</button
              >{:else}<button
                type="button"
                class="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
                onclick={parseImportSource}>Import configuration</button
              >{/if}
          </div>
        </div>{/if}
    </div>{/if}

  <SettingsInput label="Name" value={name} onChange={setName}></SettingsInput>

  <SettingsTextarea
    label="Description"
    value={description}
    onChange={setDescription}
  ></SettingsTextarea>

  <SettingsInput label="Tags" value={tags} onChange={setTags}></SettingsInput>

  <label class="block">
    <div class="text-[11px] uppercase tracking-wide text-zinc-500">
      Transport
    </div>

    <select
      class="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
      value={normalizedTransport}
      onchange={(event) => setTransport(event.currentTarget.value)}
    >
      <option value="stdio">stdio</option>

      <option value="streamable_http">streamable_http</option>

      <option value="sse">HTTP + SSE (legacy)</option>

      <option value="command">command</option>
    </select>
  </label>

  <div class="flex flex-wrap gap-x-5 gap-y-2">
    <SettingsCheckbox checked={enabled} label="Enabled" onChange={setEnabled}
    ></SettingsCheckbox>
  </div>

  <fieldset>
    <legend class="text-[11px] uppercase tracking-wide text-zinc-500"
      >Available to agents</legend
    >

    <div class="mt-2 flex flex-wrap gap-x-4 gap-y-2">
      {#each ["main", "sub", "recovery"] as const as agentKind (agentKind)}<SettingsCheckbox
          checked={allowedAgentKinds.includes(agentKind)}
          disabled={allowedAgentKinds.length === 1 &&
            allowedAgentKinds.includes(agentKind)}
          label={formatAgentKindLabel(agentKind)}
          onChange={(checked) => {
            setAllowedAgentKinds((current) =>
              checked
                ? [...current, agentKind]
                : current.filter((value) => value !== agentKind),
            );
          }}
        ></SettingsCheckbox>{/each}
    </div>
  </fieldset>

  {#if normalizedTransport === "stdio" || normalizedTransport === "command"}
    <SettingsInput
      label={normalizedTransport === "command" ? "Program" : "Command"}
      value={command}
      onChange={setCommand}
    ></SettingsInput>

    <SettingsTextarea
      label={normalizedTransport === "command" ? "Base arguments" : "Arguments"}
      value={args}
      onChange={setArgs}
      placeholder="One argument per line"
    ></SettingsTextarea>

    <SettingsInput label="Working directory" value={cwd} onChange={setCwd}
    ></SettingsInput>

    <SettingsTextarea
      label="Environment JSON"
      value={envJson}
      onChange={setEnvJson}
    ></SettingsTextarea>

    {#if normalizedTransport === "command"}<SettingsTextarea
        label="Declared tools JSON"
        value={commandToolsJson}
        onChange={setCommandToolsJson}
        placeholder="JSON array of command tool declarations"
      ></SettingsTextarea>{/if}
  {:else}
    <SettingsInput label="URL" value={url} onChange={setUrl}></SettingsInput>

    <SettingsTextarea
      label="Headers JSON"
      value={headersJson}
      onChange={setHeadersJson}
    ></SettingsTextarea>

    <SettingsInput
      label="Bearer token"
      type="password"
      value={auth}
      onChange={setAuth}
    ></SettingsInput>

    {#if server?.hasAuth}<SettingsCheckbox
        checked={hasAuth}
        label="Keep stored bearer token"
        onChange={setHasAuth}
      ></SettingsCheckbox>{/if}
  {/if}

  <div class="grid grid-cols-1 gap-2 min-[420px]:grid-cols-2">
    <SettingsInput
      label="Call timeout ms"
      value={timeoutMs}
      onChange={setTimeoutMs}
    ></SettingsInput>

    <SettingsInput
      label="Connect timeout ms"
      value={connectTimeoutMs}
      onChange={setConnectTimeoutMs}
    ></SettingsInput>
  </div>

  <SettingsTextarea
    label="Include tools"
    value={toolsInclude}
    onChange={setToolsInclude}
    placeholder="One tool name per line. Empty means all."
  ></SettingsTextarea>

  <SettingsTextarea
    label="Exclude tools"
    value={toolsExclude}
    onChange={setToolsExclude}
    placeholder="One tool name per line"
  ></SettingsTextarea>
{/snippet}
<form
  class={dialog ? "flex min-h-0 flex-1 flex-col" : "space-y-2"}
  onsubmit={(event) => {
    event.preventDefault();
    if (!testPassed) {
      setTestError(
        "Test the current configuration successfully before saving.",
      );
      return;
    }
    onSave(request);
  }}
>
  {#if dialog}
    <div class="min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-3">
      {@render fields?.()}

      {#if testing}<div
          class="rounded border border-sky-500/35 bg-sky-500/10 px-3 py-2 text-xs text-sky-200"
        >
          Connecting and discovering tools...
        </div>{:else}{#if testPassed}<div
            class="rounded border border-emerald-500/35 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-200"
          >
            <div>
              Connection successful. Discovered
              {testedToolNames.length}
              tools.
            </div>

            <div
              class="mt-1 truncate text-[11px] text-emerald-300/80"
              title={testedToolNames.join(", ")}
            >
              {testedToolNames.join(", ")}
            </div>
          </div>{:else}{#if testError}<div
              class="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-2 text-xs leading-5 text-rose-200"
            >
              {testError}
            </div>{:else}{#if testStale}<div
                class="rounded border border-amber-500/35 bg-amber-500/10 px-3 py-2 text-xs text-amber-200"
              >
                Configuration changed. Test it again before saving.
              </div>{:else}<div
                class="rounded border border-zinc-700 bg-zinc-900 px-3 py-2 text-xs text-zinc-400"
              >
                Test the connection and tool discovery before saving.
              </div>{/if}{/if}{/if}{/if}
    </div>

    <div
      class="flex flex-wrap justify-end gap-2 border-t border-zinc-800 px-4 py-3"
    >
      <button
        type="button"
        disabled={saving || testing}
        class="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
        onclick={onCancel}>Cancel</button
      >

      {#if onDelete}<button
          type="button"
          disabled={saving || testing}
          class="rounded border border-rose-500/40 px-3 py-1.5 text-xs text-rose-200 hover:bg-rose-500/10 disabled:opacity-50"
          onclick={onDelete}>Delete server</button
        >{/if}

      <button
        type="button"
        disabled={saving || testing}
        class="rounded border border-sky-500/40 px-3 py-1.5 text-xs text-sky-200 hover:bg-sky-500/10 disabled:opacity-50"
        onclick={() => void testServer()}
      >
        {#if testing}{"Testing..."}{:else}{#if testPassed}{"Test again"}{:else}{"Test connection"}{/if}{/if}
      </button>

      <button
        type="submit"
        disabled={saving || testing || !testPassed}
        class="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
      >
        {#if saving}{"Saving..."}{:else}{#if server}{"Save server"}{:else}{"Add server"}{/if}{/if}
      </button>
    </div>
  {:else}
    {@render fields?.()}

    <SettingsFormActions
      deleteLabel={onDelete ? "Delete MCP server" : undefined}
      {saving}
      saveLabel="Save server"
      {onCancel}
      {onDelete}
    ></SettingsFormActions>
  {/if}
</form>
