# Unified MCP Tool Refactor Plan

Status: implemented as a breaking replacement.

## Decision

Dolores has one extension-tool runtime: MCP.

Installed local commands are not loaded directly as `ToolSpec`. A command package declares an MCP server and its tools in a manifest. Dolores runs an embedded rmcp server for that declaration, connects to it through an in-memory duplex stream, discovers its tools with `tools/list`, and invokes them with `tools/call` like any other MCP server.

The supported package forms are:

- `Stdio`: connect to a native MCP server process through stdin/stdout.
- `StreamableHttp`: connect to a remote MCP server through Streamable HTTP.
- `Sse`: connect to a legacy HTTP+SSE MCP server (2024-11-05 transport).
- `Command`: expose declared command/subcommand tools through an embedded MCP server.

The runtime transports are stdio, Streamable HTTP, legacy HTTP+SSE, and in-memory duplex I/O. `Command` is a server implementation, not an additional wire transport.

This is an intentional breaking replacement:

- no compatibility API;
- no legacy manifest support;
- no data migration;
- no direct configured-command tool loader;
- no separate installed-tools settings or session-rule surface;
- no WebSocket transport.

Built-in Rust tools remain direct `ToolSpec` registrations. This plan concerns installed and configured extension tools.

## Ownership Model

Every managed MCP server has a package home, including remote HTTP servers. The home is a package root, not necessarily the executable directory:

```text
${mcp_servers_dir}/<server-id>/
  manifest.json
  icon.png              # optional
  bin/                  # optional
  scripts/              # optional
  ...
```

The package home owns portable server data and assets. The process `cwd` remains independent and identifies the command's working directory.

Data is split by ownership:

| Data | Owner | Reason |
| --- | --- | --- |
| id, version, name, description, tags, icon | manifest | portable package identity and presentation |
| server form and server-specific configuration | manifest | portable execution contract |
| home directory, enabled state, agent authorization | registration | machine-local installation policy |
| include/exclude tool filters and client timeouts | registration | machine-local client policy |
| bearer token | credential table | machine-local secret |

## Manifest Types

The manifest declaration is deliberately flat:

```rust
pub struct McpServerManifest {
    pub manifest_version: u32,
    pub id: String,
    pub version: String,
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub icon: Option<String>,
    pub server: McpServerSpec,
}

#[serde(tag = "type", content = "config", rename_all = "snake_case")]
pub enum McpServerSpec {
    Stdio(StdioMcpCfg),
    StreamableHttp(StreamableHttpMcpCfg),
    Sse(SseMcpCfg),
    Command(CommandServerCfg),
}
```

The variants are mutually exclusive. `SseMcpCfg` aliases `StreamableHttpMcpCfg`: both have a URL, custom headers, and an optional credential reference.

```rust
pub struct StdioMcpCfg {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
}

pub struct StreamableHttpMcpCfg {
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub credential: Option<String>,
}

pub struct CommandServerCfg {
    pub program: String,
    pub base_args: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    pub default_timeout_ms: u64,
    pub tools: Vec<CommandSubcommandCfg>,
}
```

One `CommandServerCfg` represents one logical server. Its declared root command and subcommands are the tools returned by `tools/list`; no `--help` parsing or process discovery is performed.

```rust
pub struct CommandSubcommandCfg {
    pub name: String,
    pub description: String,
    pub readonly: bool,
    pub command_path: Vec<String>,
    pub args: Vec<String>,
    pub input_schema: Value,
    pub input: CommandInputAdapterCfg,
    pub output: OutputAdapterCfg,
    pub success_exit_codes: BTreeSet<i32>,
    pub timeout_ms: Option<u64>,
}

#[serde(tag = "type", rename_all = "snake_case")]
pub enum CommandInputAdapterCfg {
    Arguments,
    JsonStdin,
}

#[serde(rename_all = "snake_case")]
pub enum OutputAdapterCfg {
    Raw,
    Json,
    JsonLines,
}
```

`Arguments` renders `${arg.name}` and `${arg.name:-default}` placeholders in declared arguments. `JsonStdin` writes the complete MCP arguments object as JSON to stdin. Output adapters return bounded raw process data, one parsed JSON value, or an array parsed from JSON Lines.

## Local Registration

```rust
pub struct McpServerRegistration {
    pub id: String,
    pub home_dir: String,
    pub enabled: bool,
    pub allowed_agent_kinds: BTreeSet<AgentKind>,
    pub tools_include: Vec<String>,
    pub tools_exclude: Vec<String>,
    pub source: McpServerSource,
    pub client: McpClientPolicy,
}

pub struct McpClientPolicy {
    pub connect_timeout_ms: Option<u64>,
    pub request_timeout_ms: Option<u64>,
}

pub enum McpServerSource {
    User,
    Imported,
    Bundled,
    Marketplace,
}
```

`McpClientPolicy` controls client behavior independently from the server manifest. Connect timeout bounds handshake creation; request timeout bounds `tools/list` and `tools/call`.

`McpServerSource` records provenance for management and presentation. It does not select a transport or grant trust.

Every authorized, enabled, and non-filtered MCP tool becomes one `ToolSpec`. There is no separate expose mode.

## Resolution Boundary

Manifest placeholders, relative paths, credentials, and registration policy are resolved before client connection:

```rust
pub struct ResolvedMcpServer {
    pub name: String,
    pub runtime: ResolvedMcpRuntime,
    pub tools_include: Vec<String>,
    pub tools_exclude: Vec<String>,
    pub request_timeout_ms: u64,
    pub connect_timeout_ms: u64,
}

pub enum ResolvedMcpRuntime {
    Stdio {
        program: PathBuf,
        args: Vec<String>,
        cwd: PathBuf,
        env: BTreeMap<String, String>,
    },
    StreamableHttp {
        url: Url,
        headers: HashMap<HeaderName, HeaderValue>,
        bearer_token: Option<String>,
    },
    Sse {
        url: Url,
        headers: HashMap<HeaderName, HeaderValue>,
        bearer_token: Option<String>,
    },
    Command(ResolvedCommandServerCfg),
}
```

Resolution order is security-sensitive:

1. Filter disabled servers and session resource policy.
2. Filter agent authorization.
3. Validate the manifest and managed package home.
4. Render templates and resolve `cwd`, paths, environment, headers, and credentials.
5. Connect the selected runtime.
6. Run `tools/list`, then apply include/exclude filters.
7. Convert each allowed remote tool directly into a `ToolSpec`.

Unauthorized servers are rejected before credentials are read or processes are started.

## Legacy HTTP+SSE

Select `HTTP + SSE (legacy)` in the sidecar editor and enter the server's SSE URL. Common `mcpServers` JSON imports accept either `"type": "sse"` or `"transport": "sse"`. URL-only imports retain the Streamable HTTP default; the two transports are selected explicitly.

```json
{
  "mcpServers": {
    "legacy-tools": {
      "type": "sse",
      "url": "http://127.0.0.1:8000/sse",
      "headers": { "X-Api-Key": "example" }
    }
  }
}
```

The client opens a GET SSE connection, waits for its `endpoint` event, and POSTs JSON-RPC messages to the advertised URI. Replies, notifications, and server requests arrive as SSE `message` events. Relative URIs resolve against the effective SSE response URL after same-origin redirects. The POST endpoint must share that origin, so custom authentication headers cannot be sent to another server. Headers and stored Bearer credentials apply to both connections.

The connection timeout includes endpoint discovery and MCP initialization. Each POST has the configured request timeout. Closing the client or timing out initialization drops the SSE response and cancels pending POSTs. Broken streams fail pending MCP requests; the client does not silently replay tool calls or create a new legacy session. Raw SSE events are bounded to 16 MiB before parsing.

## Embedded Command MCP

The command adapter uses rmcp's normal client/server machinery without starting a wrapper process:

```text
McpClient
  -> tokio::io::duplex()
  -> rmcp client transport
  -> embedded CommandMcpServer task
  -> CommandExecutor
  -> configured command process (only on tools/call)
```

`tokio::io::duplex()` supplies the bidirectional byte stream that stdio would normally provide. The client owns one end and the embedded rmcp server owns the other. MCP framing, request ids, cancellation, and responses remain standard; only the I/O carrier is in memory.

`tools/list` reads the manifest declaration and never starts the configured command. `tools/call` renders arguments, starts the configured process, supplies optional JSON stdin, enforces timeout/cancellation and allowed exit codes, then adapts stdout.

The client retains an embedded-server lease. Dropping the client cancels the server, waits for a short bounded graceful shutdown in the Tokio runtime, and aborts the task if it does not finish. Spawned command children use `kill_on_drop`; full Windows process-tree containment remains a future hardening item.

## Persistence And Replacement

The current database owns only:

- `mcp_servers`: local registration and client policy;
- `mcp_credentials`: machine-local bearer tokens;
- `session_mcp_server_rules`: per-session MCP include/exclude rules.

Schema initialization is destructive for incompatible MCP registration schemas and drops the former configured-tool tables. Old package directories are not imported or interpreted. This is a clean replacement, not an in-place upgrade path.

Manifest files are the source of truth for portable data. Listing joins registrations with manifests into `InstalledMcpServer`; presentation fields are not duplicated into database columns.

## Service And UI Surface

Core service operations are MCP-only:

```rust
list_mcp_servers()
install_mcp_server(package_path)
save_mcp_server(manifest, registration, credential)
delete_mcp_server(id)
set_mcp_server_enabled(id, enabled)
```

The sidecar exposes the same MCP terminology. Settings contains one MCP catalog supporting package install, test, enable/disable, edit, and delete. Its editor supports `stdio`, `streamable_http`, `sse`, and `command`; command tool declarations are edited as validated JSON.

Session resource settings contain only MCP server rules. The former Tools tab and tool-specific commands, DTOs, rules, and UI components are removed.

## Validation Rules

- Manifest and registration ids must match and be path-safe.
- A package home must be a real directory below the managed MCP root.
- Icon paths must remain inside the package home.
- Streamable HTTP and legacy SSE URLs must use `http` or `https`.
- Command programs and tool names must be non-empty.
- Command tool names must be unique within a server.
- Command input schemas must be JSON objects.
- `command_path` is static and cannot contain argument placeholders.
- Each command tool must declare at least one successful exit code.
- Command and client timeouts must be positive when present.
- Unresolved placeholders are rejected; `${arg.*}` is allowed only in command tool arguments.
- `tools_exclude` wins over `tools_include`.

## Verification

Required automated coverage:

- manifest file round trip and validation;
- registration database round trip with only local policy persisted;
- destructive schema replacement;
- stdio, Streamable HTTP, and legacy SSE resolution;
- credential lookup after authorization;
- embedded rmcp handshake over `tokio::io::duplex()`;
- manifest-only `tools/list` with a deliberately nonexistent command;
- include/exclude filtering;
- argument default rendering, JSON stdin, and all output adapters;
- command timeout, cancellation, successful exit-code set, and bounded diagnostics;
- deterministic embedded-server shutdown;
- frontend import, form serialization, production build, and tests.

Ripgrep is the real command fixture. Tests resolve `RIPGREP_BIN`, falling back to `rg` on `PATH`, then execute `rg --json` with success codes `{0, 1}`. They cover a match, no match with exit code 1, JSON Lines decoding, and invalid-pattern exit code 2. CI must provide ripgrep; tests do not download or silently skip it.

Final verification commands:

```powershell
cargo test -p dolores-core
cargo check -p dolores-sidecar
cd apps/sidecar
npm test
npm run build
```

## Completion Criteria

- All installed/configured extension tools enter the agent through MCP discovery.
- All managed server forms have a package home and manifest.
- Only `Stdio`, `StreamableHttp`, `Sse`, and `Command` are accepted.
- Runtime connection uses stdio, Streamable HTTP, legacy HTTP+SSE, or embedded duplex MCP.
- Command tools are declared in the manifest and do not depend on `--help` parsing.
- No legacy tool storage, runtime loader, CRUD endpoint, session rule, or settings UI remains.
- The ripgrep fixture and the full Rust/frontend verification suite pass.
