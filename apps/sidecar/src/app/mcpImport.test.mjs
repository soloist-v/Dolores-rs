import assert from "node:assert/strict";
import test from "node:test";

import { parseMcpServersImport } from "./mcpImport.ts";

test("imports the common mcpServers stdio format", () => {
  const [server] = parseMcpServersImport(
    JSON.stringify({
      mcpServers: {
        browsermcp: {
          command: "npx",
          args: ["@browsermcp/mcp@latest"],
        },
      },
    }),
  );

  assert.equal(server.name, "browsermcp");
  assert.equal(server.transport, "stdio");
  assert.equal(server.command, "npx");
  assert.deepEqual(server.args, ["@browsermcp/mcp@latest"]);
  assert.equal(server.enabled, true);
});

test("imports multiple servers and structured environment values", () => {
  const servers = parseMcpServersImport(
    JSON.stringify({
      mcpServers: {
        local: {
          command: "server.exe",
          env: { TOKEN: "secret" },
          enabled: false,
        },
        remote: {
          url: "https://example.com/mcp",
          transport: "streamable_http",
          headers: { "X-Api-Key": "secret" },
        },
      },
    }),
  );

  assert.equal(servers.length, 2);
  assert.deepEqual(servers[0].env, { TOKEN: "secret" });
  assert.equal(servers[0].enabled, false);
  assert.equal(servers[1].transport, "streamable_http");
  assert.deepEqual(servers[1].headers, { "X-Api-Key": "secret" });
});

test("rejects malformed server fields", () => {
  assert.throws(
    () =>
      parseMcpServersImport(
        '{"mcpServers":{"broken":{"command":"npx","args":"bad"}}}',
      ),
    /broken\.args must be an array of strings/,
  );
  assert.throws(
    () => parseMcpServersImport('{"mcpServers":{"broken":{}}}'),
    /requires either command or url/,
  );
});

test("imports legacy SSE from either type or transport without losing authentication", () => {
  const servers = parseMcpServersImport(
    JSON.stringify({
      mcpServers: {
        legacy: {
          type: "sse",
          url: "http://localhost:8000/sse",
          headers: { "X-Api-Key": "key" },
          auth: "token",
        },
        other: { transport: "sse", url: "https://example.com/events" },
        modern: { type: "http", url: "https://example.com/mcp" },
      },
    }),
  );
  assert.deepEqual(
    servers.map((server) => server.transport),
    ["sse", "sse", "streamable_http"],
  );
  assert.equal(servers[0].url, "http://localhost:8000/sse");
  assert.deepEqual(servers[0].headers, { "X-Api-Key": "key" });
  assert.equal(servers[0].auth, "token");
});

test("rejects unknown and conflicting remote transports", () => {
  for (const settings of [
    { type: "websocket" },
    { type: "sse", transport: "http" },
  ]) {
    assert.throws(() =>
      parseMcpServersImport(
        JSON.stringify({
          mcpServers: {
            remote: { url: "http://localhost:8000/sse", ...settings },
          },
        }),
      ),
    );
  }
});
