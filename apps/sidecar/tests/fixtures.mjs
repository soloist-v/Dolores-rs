export function createFixture() {
  const project = {
    id: "project-1",
    name: "Demo project",
    rootPath: "/workspace",
    isDefault: false,
  };
  const provider = {
    id: "provider-1",
    name: "Local provider",
    baseUrl: "http://localhost",
    key: "",
    hasKey: false,
    iconDataUrl: null,
    apiProtocol: "open_ai_chat_completions",
  };
  const model = {
    id: "model-1",
    providerId: provider.id,
    providerName: provider.name,
    name: "Test model",
    apiModel: "test",
    isDefault: true,
    maxRetries: 3,
    temperature: 0.7,
    inputModalities: ["text"],
    outputModalities: ["text"],
    modalities: "text",
    apiProtocol: "open_ai_chat_completions",
    defaultAdditionalParams: {},
    additionalParamsSchema: {},
  };
  const settings = {
    dataHome: "/data",
    dataHomeResolved: "/data",
    logDirectory: "/logs",
    logDirectoryResolved: "/logs",
    globalStopHotkey: "Ctrl+Escape",
    sessionPageSize: 10,
    workspaceOpeners: { defaultId: "file-manager", items: [] },
    desktopSettingsPath: "desktop.json",
    configYamlPath: "config.yaml",
    configYaml: "",
    configSettings: {
      agentModelId: model.id,
      agentRules: [],
      toolsManifests: [],
      commandTimeoutMaxMs: "60000",
    },
    coreConfig: {
      mainModelId: model.id,
      recoveryModelId: model.id,
      subagentModelId: model.id,
    },
    providerTemplates: [],
    providers: [provider],
    models: [model],
    mcpServers: [],
    rules: [],
  };
  const session = {
    id: "session-1",
    projectId: project.id,
    title: "Existing task",
    workspace: "/workspace",
    updatedAt: "2026-10-12T01:00:00Z",
    status: "completed",
    agentLiveStatus: "dead",
    preview: "hello",
    currentModelId: model.id,
  };
  const timeline = [
    {
      id: 1,
      sessionId: session.id,
      itemSeq: 1,
      ts: "",
      kind: "user",
      role: "user",
      content: "hello",
      status: "completed",
    },
    {
      id: 2,
      sessionId: session.id,
      itemSeq: 2,
      ts: "",
      kind: "assistant",
      role: "assistant",
      content: "**Hello** $x^2$\n\n```ts\nconst answer = 42;\n```",
      status: "completed",
    },
  ];
  return {
    project,
    provider,
    model,
    settings,
    nodeEnvironments: {
      defaultId: null,
      items: [],
      defaultInstallDirectory: "${exe_dir}/runtimes/node",
    },
    sessions: [session],
    timelines: new Map([[session.id, timeline]]),
    toolCalls: new Map(),
    agentPlans: new Map(),
    previews: new Map(),
    olderCursors: new Map(),
    olderPages: new Map(),
    requests: [],
  };
}
export async function installFixture(page, fixture) {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  await page.addInitScript(() => {
    class Events {
      static all = [];
      static seq = 0;
      closed = false;
      constructor() {
        Events.all.push(this);
        queueMicrotask(() => this.ready());
      }
      ready() {
        this.onmessage?.({
          data: JSON.stringify({
            type: "ready",
            epoch: "fixture",
            seq: Events.seq,
          }),
        });
      }
      close() {
        this.closed = true;
        this.onclose?.();
      }
      static emit(topic, payload) {
        const seq = ++Events.seq;
        for (const source of Events.all)
          if (!source.closed)
            source.onmessage?.({
              data: JSON.stringify({
                type: "changed",
                topic,
                key: "fixture",
                seq,
                metadata: payload,
              }),
            });
      }
    }
    window.WebSocket = Events;
    window.__emit = Events.emit;
    window.__reconnect = () => {
      for (const source of Events.all) if (!source.closed) source.ready();
    };
    window.__connections = () =>
      Events.all.filter((source) => !source.closed).length;
  });
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    if (!new URL(request.url()).pathname.startsWith("/api/"))
      return route.continue();
    const operation = new URL(request.url()).pathname.split("/").pop(),
      args = request.postDataJSON() || {};
    fixture.requests.push({ operation, args });
    let data;
    switch (operation) {
      case "event_states":
        data = [];
        break;
      case "event_state":
        data = fixture.eventState ?? null;
        break;
      case "load_session_page_size":
        data = 10;
        break;
      case "load_settings_overview":
        data = fixture.settings;
        break;
      case "list_node_environments":
        data = fixture.nodeEnvironments;
        break;
      case "save_node_environment":
      case "install_node_environment": {
        const value = args.request;
        const path =
          value.path ??
          `${value.targetDirectory}/node-versions/v99.0.0/installation/bin`;
        const item = {
          id: value.id ?? `node-${fixture.nodeEnvironments.items.length + 1}`,
          name: value.name,
          path,
          resolvedPath: path.replace("${exe_dir}", "/app"),
          source:
            operation === "install_node_environment" ? "installed" : "existing",
          version: "v99.0.0",
          npxVersion: "99.0.0",
          available: true,
          error: null,
        };
        fixture.nodeEnvironments.items = [
          ...fixture.nodeEnvironments.items.filter(
            (existing) => existing.id !== item.id,
          ),
          item,
        ];
        if (operation === "install_node_environment") {
          fixture.eventState = {
            requestId: value.requestId,
            stage: "completed",
            message: "Installed Node.js v99.0.0",
          };
          await page.evaluate(
            (payload) =>
              window.__emit("sidecar://node-install-progress", payload),
            fixture.eventState,
          );
        }
        data = null;
        break;
      }
      case "set_default_node_environment":
        fixture.nodeEnvironments.defaultId = args.request.id;
        data = null;
        break;
      case "delete_node_environment":
        fixture.nodeEnvironments.items = fixture.nodeEnvironments.items.filter(
          (item) => item.id !== args.request.id,
        );
        if (fixture.nodeEnvironments.defaultId === args.request.id)
          fixture.nodeEnvironments.defaultId = null;
        data = null;
        break;
      case "list_projects":
        data = [fixture.project];
        break;
      case "list_sessions": {
        let items = fixture.sessions;
        if (args.request?.projectId)
          items = items.filter((s) => s.projectId === args.request.projectId);
        if (args.request?.query)
          items = items.filter((s) =>
            s.title.toLowerCase().includes(args.request.query.toLowerCase()),
          );
        data = { items, offset: 0, hasMore: false };
        break;
      }
      case "load_session_summary":
        data = fixture.sessions.find((s) => s.id === args.sessionId);
        break;
      case "load_session_timeline":
        data = {
          items: fixture.timelines.get((args.request ?? args).sessionId) || [],
          olderCursor:
            fixture.olderCursors.get((args.request ?? args).sessionId) ?? null,
        };
        break;
      case "load_session_timeline_before":
        data = fixture.olderPages.get(args.beforeCursor) ?? {
          items: [],
          olderCursor: null,
        };
        break;
      case "load_session_timeline_entries":
        data = args.request.conversationIds.map((conversationId) => ({
          conversationId,
          items: (fixture.timelines.get(args.request.sessionId) || []).filter(
            (item) => item.id === conversationId,
          ),
        }));
        break;
      case "load_tool_call":
        data = fixture.toolCalls.get(args.toolCallDbId) ?? null;
        break;
      case "load_session_stream_preview":
        data = fixture.previews.get((args.request ?? args).sessionId) || {
          sessionId: (args.request ?? args).sessionId,
          text: "",
          reasoning: "",
          cursor: null,
        };
        break;
      case "list_workspace_opener_icons":
      case "list_pending_agent_input":
        data = [];
        break;
      case "get_agent_plan":
        data = fixture.agentPlans.get(args.request.sessionId) ?? null;
        break;
      case "get_tool_runtime_state":
        data = fixture.toolRuntimeState ?? null;
        break;
      case "get_session_model_settings":
        data = { modelId: fixture.model.id, modelAdditionalParams: {} };
        break;
      case "get_session_resource_settings":
        data = { mcpRules: [], mcpServers: [] };
        break;
      case "send_user_input": {
        const session = {
          ...fixture.sessions[0],
          id: "new-session",
          title: "New browser task",
        };
        fixture.sessions = [session, ...fixture.sessions];
        fixture.timelines.set(session.id, [
          {
            id: 3,
            sessionId: session.id,
            itemSeq: 1,
            ts: "",
            kind: "user",
            role: "user",
            content: args.request.text,
            status: "completed",
          },
        ]);
        data = {
          session,
          sessions: fixture.sessions,
          timeline: fixture.timelines.get(session.id),
          timelineOlderCursor: null,
          status: "completed",
        };
        break;
      }
      case "save_desktop_settings":
        fixture.settings = { ...fixture.settings, ...args.request };
        data = null;
        break;
      case "save_core_config":
        fixture.settings = { ...fixture.settings, coreConfig: args.request };
        data = fixture.settings;
        break;
      case "test_mcp_server":
        data = [{ name: "echo" }];
        break;
      case "save_mcp_server": {
        const saved = {
          ...args.request,
          id: args.request.id ?? "new-mcp-server",
          version: "1.0.0",
          auth: "",
          hasAuth: args.request.hasAuth || Boolean(args.request.auth),
          iconDataUrl: null,
          homeDir: "${mcp_servers_dir}/new-mcp-server",
          homeDirResolved: "/data/mcp-servers/new-mcp-server",
          details: args.request.url || args.request.command,
        };
        fixture.settings.mcpServers = [
          ...fixture.settings.mcpServers.filter(
            (server) => server.id !== saved.id,
          ),
          saved,
        ];
        data = fixture.settings;
        break;
      }
      case "save_provider":
        fixture.settings.providers.push({
          ...fixture.provider,
          ...args.request,
          id: "new-provider",
        });
        data = fixture.settings;
        break;
      default:
        data = null;
    }
    await route.fulfill({ json: data ?? null });
  });
  return errors;
}
