export type ImportedMcpServer = {
  name: string;
  enabled: boolean;
  transport: "stdio" | "streamable_http" | "sse";
  command: string;
  args: string[];
  cwd: string;
  env: Record<string, string>;
  url: string;
  headers: Record<string, string>;
  auth: string;
};

export function parseMcpServersImport(source: string): ImportedMcpServer[] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(source);
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    throw new Error(`Invalid JSON: ${detail}`);
  }

  const root = objectValue(parsed, "Configuration");
  const servers = objectValue(root.mcpServers, '"mcpServers"');
  const entries = Object.entries(servers);
  if (entries.length === 0) {
    throw new Error('"mcpServers" must contain at least one server.');
  }

  return entries.map(([name, candidate]) => {
    if (!name.trim()) {
      throw new Error("MCP server names cannot be empty.");
    }
    const server = objectValue(candidate, `MCP server "${name}"`);
    const command = optionalString(server.command, `${name}.command`);
    const url = optionalString(server.url, `${name}.url`);
    if (!command && !url) {
      throw new Error(`MCP server "${name}" requires either command or url.`);
    }
    const transport = command
      ? "stdio"
      : normalizeTransport(
          optionalString(server.transport, `${name}.transport`),
          optionalString(server.type, `${name}.type`),
        );

    return {
      name: name.trim(),
      enabled: optionalBoolean(server.enabled, `${name}.enabled`) ?? true,
      transport,
      command,
      args: stringArray(server.args, `${name}.args`),
      cwd: optionalString(server.cwd, `${name}.cwd`),
      env: stringRecord(server.env, `${name}.env`),
      url,
      headers: stringRecord(server.headers, `${name}.headers`),
      auth: optionalString(server.auth, `${name}.auth`),
    };
  });
}

function objectValue(value: unknown, label: string): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`${label} must be a JSON object.`);
  }
  return value as Record<string, unknown>;
}

function optionalString(value: unknown, label: string): string {
  if (value == null) {
    return "";
  }
  if (typeof value !== "string") {
    throw new Error(`${label} must be a string.`);
  }
  return value.trim();
}

function optionalBoolean(value: unknown, label: string): boolean | null {
  if (value == null) {
    return null;
  }
  if (typeof value !== "boolean") {
    throw new Error(`${label} must be a boolean.`);
  }
  return value;
}

function stringArray(value: unknown, label: string): string[] {
  if (value == null) {
    return [];
  }
  if (!Array.isArray(value) || value.some((item) => typeof item !== "string")) {
    throw new Error(`${label} must be an array of strings.`);
  }
  return value as string[];
}

function stringRecord(value: unknown, label: string): Record<string, string> {
  if (value == null) {
    return {};
  }
  const record = objectValue(value, label);
  for (const [key, entry] of Object.entries(record)) {
    if (typeof entry !== "string") {
      throw new Error(`${label}.${key} must be a string.`);
    }
  }
  return record as Record<string, string>;
}

function normalizeTransport(
  transport: string,
  type: string,
): "streamable_http" | "sse" {
  const normalize = (value: string): "streamable_http" | "sse" => {
    switch (value) {
      case "":
      case "http":
      case "streamable-http":
      case "streamable_http":
        return "streamable_http";
      case "sse":
        return "sse";
      default:
        throw new Error(`Unsupported MCP transport: ${value}`);
    }
  };
  if (transport && type && normalize(transport) !== normalize(type)) {
    throw new Error("MCP transport and type must specify the same transport.");
  }
  return normalize(transport || type);
}
