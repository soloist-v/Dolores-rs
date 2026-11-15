import type { SettingsTab } from "../../api/contracts/settings";
import type { WorkspaceOpenerSettings } from "../../api/contracts/settings";
import type { WorkspaceOpenersSettings } from "../../api/contracts/settings";
import type { ApiProtocol } from "../../api/contracts/settings";
import type { ModelSettings } from "../../api/contracts/settings";
import type { SaveModelRequest } from "../../api/contracts/settings";
import type { McpServerSettings } from "../../api/contracts/settings";
import type { SaveMcpServerRequest } from "../../api/contracts/settings";
import type { AdditionalParamComponentName } from "../../api/contracts/settings";
import type { AdditionalParamField } from "../../api/contracts/settings";
import { isRecord } from "../../lib/format";
import { asString } from "../../lib/format";

export const SETTINGS_TABS: ReadonlyArray<{ id: SettingsTab; label: string }> =
  [
    { id: "desktop", label: "Desktop" },
    { id: "agents", label: "Agents" },
    { id: "models", label: "Models" },
    { id: "mcp", label: "MCP" },
    { id: "installations", label: "Environments & installers" },
    { id: "rules", label: "Rules" },
  ];

export const BUILTIN_WORKSPACE_ICONS: ReadonlyArray<{
  value: string;
  label: string;
}> = [
  { value: "folder", label: "Folder" },
  { value: "terminal", label: "Terminal" },
  { value: "code", label: "Code editor" },
  { value: "linux", label: "Linux / WSL" },
  { value: "app", label: "Application" },
];

export const API_PROTOCOL_OPTIONS: Array<{
  value: ApiProtocol;
  label: string;
}> = [
  { value: "open_ai_responses", label: "OpenAI Responses API" },
  { value: "open_ai_chat_completions", label: "OpenAI Chat Completions API" },
  { value: "anthropic_messages", label: "Anthropic Messages API" },
];

export const FALLBACK_WORKSPACE_OPENERS: WorkspaceOpenersSettings = {
  defaultId: "file-manager",
  items: [
    {
      id: "file-manager",
      label: "File Explorer",
      kind: "fileManager",
      command: "",
      args: [],
      icon: "folder",
      enabled: true,
    },
  ],
};

export function mcpServerRequestFromSettings(
  server: McpServerSettings,
): SaveMcpServerRequest {
  return {
    id: server.id,
    name: server.name,
    description: server.description,
    tags: server.tags,
    enabled: server.enabled,
    transport: normalizeMcpTransport(server.transport),
    command: server.command,
    args: server.args,
    cwd: server.cwd,
    envJson: server.envJson,
    url: server.url,
    headersJson: server.headersJson,
    auth: server.auth,
    hasAuth: server.hasAuth,
    credentialRef: server.credentialRef ?? null,
    timeoutMs: server.timeoutMs,
    connectTimeoutMs: server.connectTimeoutMs,
    toolsInclude: server.toolsInclude,
    toolsExclude: server.toolsExclude,
    allowedAgentKinds: server.allowedAgentKinds,
    commandToolsJson: server.commandToolsJson,
  };
}

export function additionalParamsFields(
  schema: Record<string, unknown>,
): AdditionalParamField[] {
  const fields: AdditionalParamField[] = [];

  function visit(node: Record<string, unknown>, path: string[]) {
    const properties = schemaProperties(node);
    if (properties.length > 0) {
      for (const [key, child] of properties) {
        visit(child, [...path, key]);
      }
      return;
    }
    if (path.length === 0) {
      return;
    }

    const ui = isRecord(node["x-ui"]) ? node["x-ui"] : {};
    const component = resolveAdditionalParamComponent(node, ui);
    if (!component) {
      return;
    }
    fields.push({
      component,
      description: asString(ui.description) ?? asString(node.description),
      label:
        asString(ui.label) ??
        asString(node.title) ??
        formatAdditionalParamLabel(path.at(-1) ?? ""),
      path,
      schema: node,
      ui,
    });
  }

  visit(schema, []);
  return fields;
}

export function schemaProperties(
  schema: Record<string, unknown>,
): Array<[string, Record<string, unknown>]> {
  if (!isRecord(schema.properties)) {
    return [];
  }
  const properties: Array<[string, Record<string, unknown>]> = [];
  for (const [key, value] of Object.entries(schema.properties)) {
    if (isRecord(value)) {
      properties.push([key, value]);
    }
  }
  return properties.sort(
    ([, left], [, right]) =>
      additionalParamOrder(left) - additionalParamOrder(right),
  );
}

export function resolveAdditionalParamComponent(
  schema: Record<string, unknown>,
  ui: Record<string, unknown>,
): AdditionalParamComponentName | null {
  const configured = asString(ui.component);
  if (
    configured === "segmented" ||
    configured === "select" ||
    configured === "switch" ||
    configured === "slider" ||
    configured === "number" ||
    configured === "text"
  ) {
    return configured;
  }
  if (additionalParamEnum(schema).length > 0) {
    return "select";
  }
  switch (schema.type) {
    case "boolean":
      return "switch";
    case "number":
    case "integer":
      return "number";
    case "string":
      return "text";
    default:
      return null;
  }
}

export function additionalParamEnum(
  schema: Record<string, unknown>,
): Array<string | number | boolean> {
  if (!Array.isArray(schema.enum)) {
    return [];
  }
  return schema.enum.filter(
    (value): value is string | number | boolean =>
      typeof value === "string" ||
      typeof value === "number" ||
      typeof value === "boolean",
  );
}

export function additionalParamOrder(schema: Record<string, unknown>): number {
  const ui = isRecord(schema["x-ui"]) ? schema["x-ui"] : null;
  return schemaNumber(ui?.order) ?? 0;
}

export function getNestedValue(
  value: Record<string, unknown>,
  path: string[],
): unknown {
  let current: unknown = value;
  for (const key of path) {
    if (!isRecord(current)) {
      return undefined;
    }
    current = current[key];
  }
  return current;
}

export function setNestedValue(
  value: Record<string, unknown>,
  path: string[],
  nextValue: unknown | undefined,
): Record<string, unknown> {
  function update(
    current: Record<string, unknown>,
    index: number,
  ): Record<string, unknown> {
    const key = path[index];
    const next = { ...current };
    if (index === path.length - 1) {
      if (nextValue === undefined) {
        delete next[key];
      } else {
        next[key] = nextValue;
      }
      return next;
    }

    const nested = update(
      isRecord(current[key]) ? current[key] : {},
      index + 1,
    );
    if (nextValue === undefined && Object.keys(nested).length === 0) {
      delete next[key];
    } else {
      next[key] = nested;
    }
    return next;
  }

  return path.length > 0 ? update(value, 0) : value;
}

export function formatAdditionalParamOption(
  value: string | number | boolean,
): string {
  return typeof value === "boolean" ? (value ? "On" : "Off") : String(value);
}

export function formatAdditionalParamLabel(value: string): string {
  return value
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (character) => character.toUpperCase());
}

export function schemaNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value)
    ? value
    : undefined;
}

export function saveModelRequestFromSettings(
  model: ModelSettings,
  defaultAdditionalParams: Record<
    string,
    unknown
  > = model.defaultAdditionalParams,
): SaveModelRequest {
  return {
    id: model.id,
    providerId: model.providerId,
    name: model.name,
    apiModel: model.apiModel,
    apiProtocol: model.apiProtocol,
    isDefault: model.isDefault,
    maxRetries: model.maxRetries,
    maxContextTokens: model.maxContextTokens,
    maxCompletionTokens: model.maxCompletionTokens,
    maxParallelToolCalls: model.maxParallelToolCalls,
    temperature: model.temperature,
    additionalParamsSchema: model.additionalParamsSchema,
    defaultAdditionalParams,
    webSearch: model.webSearch ?? "local",
    inputModalities: model.inputModalities,
    outputModalities: model.outputModalities,
  };
}

export function parseAdditionalParamsObject(
  text: string,
): { value: Record<string, unknown> } | { error: string } {
  try {
    const value: unknown = JSON.parse(text);
    if (!isRecord(value)) {
      return { error: "Must be a JSON object." };
    }
    return { value };
  } catch {
    return { error: "Must be valid JSON." };
  }
}

export function workspaceOpenerSummary(item: WorkspaceOpenerSettings): string {
  if (item.kind === "fileManager") {
    return "File manager";
  }
  return item.command || "Command not configured";
}

export function formatTokenLimitInput(
  value: number | null | undefined,
): string {
  return value != null && value > 0 ? String(value) : "";
}

export function formatOptionalTokenLimit(
  value: number | null | undefined,
): string {
  return value != null && value > 0 ? value.toLocaleString() : "auto";
}

export function normalizeMcpTransport(value: string): string {
  const normalized = value.trim();
  if (normalized === "http" || normalized === "streamable-http") {
    return "streamable_http";
  }
  if (
    normalized === "streamable_http" ||
    normalized === "sse" ||
    normalized === "command"
  ) {
    return normalized;
  }
  return "stdio";
}
