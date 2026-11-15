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
      partIndex: 1,
      ts: "",
      kind: "user",
      role: "user",
      content: "hello",
      status: "completed",
    },
    {
      id: 2,
      sessionId: session.id,
      partIndex: 2,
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
    installations: {
      bundledRuntimes: {
        pythonVersion: "3.13.15",
        nodeVersion: "v26.13.0",
        uvVersion: "0.12.3",
      },
      packages: [
        {
          digest: "custom-node",
          builtin: false,
          manifest: {
            protocol: 1,
            id: "example.node",
            version: "1.0.0",
            name: "Custom Node setup",
            description: "A user-imported environment installer",
            platforms: ["linux-x86_64"],
            inputs: {
              name: {
                label: "Environment name",
                kind: "string",
                default: "Node.js",
                choices: [],
              },
              target: {
                label: "Installation directory on the host",
                kind: "directory",
                default: "${exe_dir}/bin/node",
                choices: [],
              },
            },
            outputs: [
              {
                kind: "environment",
                runtime: "node",
                root: "${input.target}",
                key: "environment:node:${input.target}",
                lifetime: "registered",
              },
            ],
            scripts: { install: "install.sh", verify: "verify.sh" },
            resources: [],
            requires: [],
          },
        },
      ],
      resources: [],
      defaults: {},
      jobs: [],
      icons: {},
      platform: "linux-x86_64",
      defaultInstallRoot: "${exe_dir}/bin",
    },
    sessions: [session],
    timelines: new Map([[session.id, timeline]]),
    runs: new Map([
      [session.id, { runId: "fixture-run", resolution: { kind: "completed" } }],
    ]),
    toolCalls: new Map(),
    agentPlans: new Map(),
    agentDirectories: new Map(),
    fileChanges: new Map(),
    fileDiffs: new Map(),
    previews: new Map(),
    olderCursors: new Map(),
    olderPages: new Map(),
    requests: [],
    browsers: new Map(),
    childSessions: [],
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
  const uploads = new Map();
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    if (!new URL(request.url()).pathname.startsWith("/api/"))
      return route.continue();
    const parsed = new URL(request.url());
    if (
      parsed.pathname === "/api/input_resources" &&
      request.method() === "POST"
    ) {
      const uploadId = crypto.randomUUID(),
        bytes = request.postDataBuffer();
      const item = {
        uploadId,
        draftId: parsed.searchParams.get("draftId"),
        label: parsed.searchParams.get("label"),
        mime: parsed.searchParams.get("mime"),
        fileId: uploadId.replaceAll("-", ""),
        byteLength: bytes.length,
        createdAt: Date.now(),
      };
      uploads.set(uploadId, { ...item, bytes });
      await route.fulfill({ json: item });
      return;
    }
    if (
      request.method() === "GET" &&
      (/\/api\/input_resources\//.test(parsed.pathname) ||
        /\/files\//.test(parsed.pathname))
    ) {
      const id = parsed.pathname.split("/").pop();
      const item =
        uploads.get(id) || [...uploads.values()].find((u) => u.fileId === id);
      await route.fulfill(
        item
          ? { body: item.bytes, contentType: item.mime }
          : { status: 404, body: "missing" },
      );
      return;
    }
    const operation = parsed.pathname.split("/").pop(),
      args = request.postDataJSON() || {};
    fixture.requests.push({ operation, args });
    let data;
    switch (operation) {
      case "list_session_references":
        data = {
          items: fixture.sessions.filter(
            (s) => !(args.request.excludeSessionIds ?? []).includes(s.id),
          ),
          offset: 0,
          hasMore: false,
        };
        break;
      case "list_reference_directory":
        data = {
          currentPath: args.request.path ?? "/workspace",
          parentPath: "/",
          entries: [
            {
              name: "main.rs",
              path: "/workspace/main.rs",
              kind: "file",
              size: 12,
            },
            { name: "src", path: "/workspace/src", kind: "directory" },
          ],
          offset: 0,
          hasMore: false,
        };
        break;
      case "file_changes":
        data = (fixture.fileChanges.get(args.sessionId) ?? []).filter(
          (run) => !args.runIds || args.runIds.includes(run.runId),
        );
        break;
      case "file_change_diff":
        data = fixture.fileDiffs.get(
          `${args.sessionId}:${args.runId}:${args.path}`,
        ) ?? { patch: "", truncated: false, interrupted: false };
        break;
      case "agent_conversation": {
        const id = args.sessionId;
        const snapshot = fixture.snapshots?.get(id) ?? {
          sessionId: id,
          generation: `generation-${id}`,
          historyRevision: 0,
          asOfCommit: 1,
          upperSeq: 10000,
        };
        const preview = fixture.previews.get(id) ?? {
          sessionId: id,
          parts: [],
          reset: true,
          cursor: null,
        };
        const unchanged =
          args.known?.generation === snapshot.generation &&
          args.known?.historyRevision === snapshot.historyRevision &&
          args.known?.asOfCommit === snapshot.asOfCommit;
        data = {
          snapshot,
          preview:
            args.cursor !== null && args.cursor === preview.cursor
              ? { ...preview, parts: [], reset: false }
              : preview,
          timeline: unchanged
            ? null
            : {
                snapshot,
                run: fixture.runs.get(id) ?? null,
                items: fixture.timelines.get(id) ?? [],
                olderCursor: fixture.olderCursors.get(id) ?? null,
              },
        };
        break;
      }
      case "agent_overview": {
        const base = (session) => ({
          id: session.id,
          parent_id: null,
          title: session.title,
          task: null,
          lifecycle: "open",
          activity: "idle",
          current_run_id: null,
          can_send: false,
          can_wait: false,
          can_close: false,
        });
        const entry = (agent) => ({
          agent,
          lastRun:
            !["idle", "closed"].includes(agent.activity) && agent.current_run_id
              ? { runId: agent.current_run_id, resolution: null }
              : (fixture.runs.get(agent.id) ?? null),
          available: true,
          error: null,
          updatedAt: "2026-11-02T00:00:00Z",
        });
        const all = fixture.sessions.map((session) => ({
          sessionId: session.id,
          title: session.title,
          agents: (
            fixture.agentDirectories.get(session.id)?.agents ?? [base(session)]
          ).map(entry),
        }));
        const agents = all.flatMap((group) => group.agents);
        const active = (item) =>
          !["idle", "closed"].includes(item.agent.activity);
        const waiting = (item) =>
          ["awaiting_input", "awaiting_messages", "joining_children"].includes(
            item.agent.activity,
          );
        let groups = all.filter(
          (group) =>
            (!args.request.activeOnly || group.agents.some(active)) &&
            (!args.request.query ||
              group.agents.some((item) =>
                (item.agent.title + item.agent.id)
                  .toLowerCase()
                  .includes(args.request.query.toLowerCase()),
              )),
        );
        const count = groups.length;
        data = {
          groups: groups.slice(
            args.request.offset,
            args.request.offset + args.request.limit,
          ),
          counts: {
            total: agents.length,
            running: agents.filter((a) => active(a) && !waiting(a)).length,
            waiting: agents.filter(waiting).length,
            idle: agents.filter((a) => a.agent.activity === "idle").length,
            closed: agents.filter((a) => a.agent.activity === "closed").length,
          },
          totalGroups: count,
          offset: args.request.offset,
          hasMore: count > args.request.offset + args.request.limit,
          selected:
            agents.find(
              (item) => item.agent.id === args.request.selectedAgentId,
            ) ?? null,
        };
        break;
      }
      case "agent_directory":
        data = fixture.agentDirectories.get(args.sessionId) ?? null;
        break;
      case "load_subagent_timeline": {
        const rows = fixture.timelines.get(args.request.childId) ?? [];
        const page = args.request.page ?? 1,
          size = args.request.pageSize ?? 20;
        data = {
          items: rows.slice((page - 1) * size, page * size),
          total: rows.length,
          page,
          pageSize: size,
          hasMore: rows.length > page * size,
        };
        break;
      }

      case "get_session_browser":
      case "show_session_browser": {
        const root =
          fixture.browserRoots?.get(args.sessionId) ?? args.sessionId;
        const current = fixture.browsers.get(root) ?? {
          rootSessionId: root,
          available: true,
          open: false,
          pageCount: 0,
        };
        data =
          operation === "show_session_browser"
            ? {
                ...current,
                open: true,
                pageCount: Math.max(1, current.pageCount),
              }
            : current;
        fixture.browsers.set(root, data);
        break;
      }
      case "close_session_browser": {
        const root =
          fixture.browserRoots?.get(args.sessionId) ?? args.sessionId;
        data = {
          rootSessionId: root,
          available: true,
          open: false,
          pageCount: 0,
        };
        fixture.browsers.set(root, data);
        break;
      }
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
      case "installation_overview":
        data = fixture.installations;
        break;
      case "adopt_environment": {
        const value = args.request;
        const item = {
          id: `resource-${fixture.installations.resources.length + 1}`,
          kind: "environment",
          key: `environment:${value.runtime}:${value.path}`,
          name: value.name,
          runtime: value.runtime,
          root: value.path,
          version: "v99.0.0",
          createdAt: 0,
          commands:
            value.runtime === "node"
              ? { node: "bin/node", npm: "bin/npm", npx: "bin/npx" }
              : { [value.runtime]: value.runtime },
          env: {},
        };
        fixture.installations.resources.push(item);
        data = item;
        break;
      }
      case "set_default_environment":
        fixture.installations.defaults[args.request.runtime] = args.request.id;
        data = null;
        break;
      case "rename_installed_resource":
        fixture.installations.resources.find(
          (item) => item.id === args.request.id,
        ).name = args.request.name;
        data = null;
        break;
      case "delete_installed_resource":
        fixture.installations.resources =
          fixture.installations.resources.filter(
            (item) => item.id !== args.request.id,
          );
        for (const [runtime, id] of Object.entries(
          fixture.installations.defaults,
        ))
          if (id === args.request.id)
            delete fixture.installations.defaults[runtime];
        data = null;
        break;
      case "plan_installation": {
        const installer = fixture.installations.packages.find(
          (item) => item.digest === args.request.digest,
        );
        fixture.installPlan = {
          id: "plan-1",
          package: installer,
          inputs: args.request.inputs,
          outputs: installer.manifest.outputs.map((output) => ({
            ...output,
            root: output.root?.replace(
              /\$\{input\.(\w+)\}/g,
              (_, name) => args.request.inputs[name],
            ),
            key: output.key.replace(
              /\$\{input\.(\w+)\}/g,
              (_, name) => args.request.inputs[name],
            ),
          })),
          createdAt: 0,
          expiresAt: 9999999999,
        };
        data = fixture.installPlan;
        break;
      }
      case "start_installation": {
        data = {
          id: "job-1",
          plan: fixture.installPlan,
          state: "running",
          message: "Installing",
          log: "Starting custom installer",
          createdAt: 0,
          updatedAt: 0,
        };
        fixture.installations.jobs.push(data);
        break;
      }
      case "get_install_job":
        data = fixture.installations.jobs.find(
          (job) => job.id === args.request.id,
        );
        break;
      case "cancel_installation":
        Object.assign(
          fixture.installations.jobs.find((job) => job.id === args.request.id),
          { state: "cancelled", message: "Cancelled" },
        );
        data = null;
        break;
      case "verify_installation":
        data = fixture.installations.jobs.find(
          (job) => job.id === args.request.id,
        );
        Object.assign(data, {
          state: "succeeded",
          message: "Installed and verified",
          log: "Verified existing installation",
        });
        break;
      case "abandon_installation":
        Object.assign(
          fixture.installations.jobs.find((job) => job.id === args.request.id),
          { state: "abandoned", message: "Registration abandoned" },
        );
        data = null;
        break;
      case "import_installer":
        data = {
          ...fixture.installations.packages[0],
          digest: "imported",
          builtin: false,
          manifest: {
            ...fixture.installations.packages[0].manifest,
            name: "Imported installer",
            id: "user.installer",
          },
        };
        fixture.installations.packages.push(data);
        break;
      case "delete_installer":
        fixture.installations.packages = fixture.installations.packages.filter(
          (item) => item.digest !== args.request.digest,
        );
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
      case "list_child_sessions":
        data = { items: fixture.childSessions, offset: 0, hasMore: false };
        break;
      case "load_session_timeline":
        data = {
          snapshot: fixture.snapshots?.get((args.request ?? args).sessionId),
          run: fixture.runs.get((args.request ?? args).sessionId) ?? null,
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
          run: fixture.runs.get(args.request.sessionId) ?? null,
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
          parts: [],
          reset: true,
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
      case "input_document_host":
        data = {
          hostId: "fixture-host",
          limits: {
            bodyBytes: 262144,
            resources: 32,
            occurrences: 128,
            fileBytes: 16777216,
            totalBytes: 67108864,
          },
        };
        break;
      case "input_conversation_boundary":
        data = {
          storeGeneration: "fixture",
          throughCommitSeq: 4,
          throughMessageSeq: 2,
          historyRevision: 0,
        };
        break;
      case "get_agent_configuration": {
        const session =
          fixture.sessions.find((s) => s.id === args.request.sessionId) ??
          fixture.sessions[0];
        data = {
          binding: {
            projectId: session.projectId,
            workspace: { kind: "external", canonicalPath: session.workspace },
          },
          execution: {
            modelId: session.currentModelId ?? fixture.model.id,
            modelParameters: {},
          },
          revision: 1,
          capabilities: {
            project: {
              editable: false,
              reason: "Create a new session to change project",
              effectiveAt: "creation",
            },
            workspace: {
              editable: false,
              reason: "Create a new session to change workspace",
              effectiveAt: "creation",
            },
            model: { editable: true, effectiveAt: "next_model_request" },
          },
        };
        break;
      }
      case "get_session_model_settings":
        data = {
          revision: 1,
          modelId: fixture.model.id,
          modelAdditionalParams: {},
        };
        break;
      case "get_session_resource_settings":
        data = { mcpRules: [], mcpServers: [] };
        break;
      case "send_user_input": {
        if (fixture.sendInputError) {
          await route.fulfill({ status: 409, body: fixture.sendInputError });
          return;
        }
        const existing = fixture.sessions.find(
          (item) => item.id === args.request.target.sessionId,
        );
        const session = existing ?? {
          ...fixture.sessions[0],
          id: "new-session",
          title: "New browser task",
        };
        if (!existing) fixture.sessions = [session, ...fixture.sessions];
        const document = structuredClone(args.request.document);
        for (const resource of Object.values(document.resources))
          if (resource.source?.kind === "upload")
            resource.source = {
              kind: "owned_file",
              fileId: uploads.get(resource.source.uploadId).fileId,
            };
        const timeline = fixture.timelines.get(session.id) ?? [];
        const id = Math.max(0, ...timeline.map((item) => item.id)) + 1;
        fixture.timelines.set(session.id, [
          ...timeline,
          {
            id,
            sessionId: session.id,
            partIndex: id,
            ts: "",
            kind: "user",
            role: "user",
            content: args.request.document.body,
            status: "completed",
            metadata: {
              input_document: document,
              runtime_input_status: args.request.target.runId
                ? "accepted"
                : "applied",
            },
          },
        ]);
        data = {
          session,
          sessions: fixture.sessions,
          timeline: fixture.timelines.get(session.id),
          timelineOlderCursor: null,
          status: "completed",
          inputReceipt: {
            input_id: `input-${id}`,
            run_id: args.request.target.runId ?? "new-run",
            command_key: args.request.commandKey,
            sequence: id,
          },
          run: {
            run_id: args.request.target.runId ?? "new-run",
            state: args.request.target.runId
              ? { state: "active", stage: "executing_tools" }
              : {
                  state: "finished",
                  outcome: { intent: { kind: "completed" } },
                },
          },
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
