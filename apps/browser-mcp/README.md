# Dolores Browser MCP

Rust MCP host and Chrome, Edge, Firefox extensions. Runtime execution does not require Node.js. Node.js, TypeScript and wasm-pack are build tools.

```text
MCP client -- stdio / Streamable HTTP --> Rust host
                                            |
                                  authenticated loopback IPC
                                            |
                                 Native Messaging relay
                                            |
                              browser extension background
                                  |                  |
                            Rust/WASM DOM        Chromium CDP

Rust host -- WebDriver BiDi --> Firefox Remote Agent
```

The reusable contracts and semantic engine live in `crates/dolores-browser`. Application entrypoints and browser API adapters live here. `dolores-server` remains a library.

WASM executes only in the extension background. Content scripts collect bounded DOM facts and perform browser actions through a narrow internal message channel; they never compile WASM inside a website. Each frame/document has an independent Rust reference registry. Navigation, registry eviction and background restarts invalidate old references rather than reusing them.

## Build

Install the desktop Rust toolchain, `wasm32-unknown-unknown`, wasm-pack and Node.js. Then, from the workspace root:

```bash
cargo xtask browser
cargo xtask browser --debug
cargo xtask browser --offline --skip-install
cargo xtask browser --target x86_64-pc-windows-msvc --container fedora-dev
```

No container is selected by default. Windows builds from Linux use cargo-xwin, just like the desktop build. The installed wasm-bindgen version must match the pinned WASM crate; wasm-pack uses an installed/cached matching binary or installs it through its normal workflow.

Offline builds disable wasm-pack tool installation as well as Cargo/npm downloads. Make the matching `wasm-bindgen` executable available on `PATH` before using `--offline`.

Outputs are in `dist/browser-mcp/<target>/<debug|release>/`:

- `dolores-browser-mcp[.exe]`: native MCP host and Native Messaging relay.
- `extensions/chrome`, `extensions/edge`, `extensions/firefox`: unpacked extensions with packaged WASM.
- `dolores-browser-chrome.crx`, `dolores-browser-edge.crx`: signed CRX3 developer packages.
- `dolores-browser-<browser>.zip`: extension archives; the Firefox archive is unsigned and requires Mozilla signing for permanent installation on release Firefox.
- `identity.json`: extension IDs derived from the actual signing key (Firefox uses its manifest ID).

Sidecar desktop builds (`cargo xtask build linux|windows`) run this build for the same target and profile. The executable embeds one shared native host and the three browser packages. CRX packages and the Firefox ZIP are also copied beside Dolores in `dist/<target>/<debug|release>/`, including with `--no-bundle`. Tauri's development/build hooks prepare these assets too; direct Cargo builds of Sidecar require `cargo xtask browser` with the matching target/profile first.

### Signing identity

The first build creates a 2048-bit RSA private key at `.local/build-keys/browser-mcp.pem`, ignored by Git. Subsequent builds reuse it. Set `DOLORES_BROWSER_SIGNING_KEY` to an existing RSA PKCS#8 or PKCS#1 PEM file to share an identity across build machines/CI. An explicitly supplied missing/invalid key fails the build. Back up the key securely; changing or deleting it changes the Chrome/Edge extension IDs. Private keys are never embedded or distributed.

Both CRX3 proofs and unpacked extension manifests use the same public key. Native Messaging registration reads the generated `identity.json`, so it stays consistent with the package. These developer signatures do not replace browser-store distribution requirements.

## Use with Dolores

1. Launch Dolores once. It prepares a versioned native host in the user's browser-MCP data directory and registers it for Chrome, Edge and Firefox. Installed Linux Flatpak browser locations are included. Browser packages are also exported to that directory's `extensions/` folder. No installer job, profile path or verification step is required.
2. Load the browser extension. For Chrome/Edge development use **Load unpacked** with `extensions/<browser>/` from the build output, or install the CRX where browser policy permits it. Firefox development testing uses **about:debugging → This Firefox → Load Temporary Add-on**. Release Firefox requires a Mozilla-signed add-on for permanent installation.
3. Open the extension popup and click **Copy configuration**, then paste the JSON into the MCP client. The popup obtains the real executable path and arguments from the native host, even before an MCP server is running.
4. If website access is limited, click **Allow website access** and approve the browser prompt. Browser connections use a persistent automatically generated `instanceId`; no filesystem Profile input is needed.

The MCP host starts and stops with the stdio client. Chrome, Edge and Firefox can connect to the same host. Use one stdio registration per data directory; additional clients can use its authenticated HTTP endpoint.

Browser MCP no longer uses Dolores installers. Existing installation history and resources are retained; retired built-in entries disappear from the installer catalog. Node.js and imported environment/extension installers remain independent.

## Standalone setup

Without Sidecar, register the native host once for each browser you use. Read the Chromium ID from the build output's `identity.json`:

```bash
dolores-browser-mcp register-host --browser chrome --extension-id <chrome-id-from-identity.json>
dolores-browser-mcp register-host --browser edge --extension-id <edge-id-from-identity.json>
dolores-browser-mcp register-host --browser firefox --extension-id browser-mcp@dolores.app
```

`--manifest-dir` supports custom Chromium user-data directories. On Windows, registration also writes the current user's Native Messaging registry value. Registration records the data directory beside the native executable. A store-assigned ID must be registered explicitly with `--extension-id`.

Open the extension popup to copy its complete configuration. Its equivalent structure is:

```json
{
  "mcpServers": {
    "dolores-browser": {
      "command": "/absolute/path/to/dolores-browser-mcp",
      "args": ["serve", "--profiles", "all"]
    }
  }
}
```

Or run an independent HTTP service:

```bash
dolores-browser-mcp serve --transport http --profiles all
```

The host binds an ephemeral loopback port. Its private `runtime.json` contains the address and bearer token. Native hosts read that file automatically. HTTP MCP clients use `/mcp` with `Authorization: Bearer <token>`. `/connections` provides current state and `/events` broadcasts lightweight invalidations; subscribe before the initial query and refetch after reconnect or a lag indication. Browser web origins and URL query tokens are rejected on these local IPC endpoints.

The browser-owned native relay can start before the MCP service. The popup then displays `waiting_for_server`; the relay waits and connects automatically when the MCP service becomes available. Closing the browser connection stops the relay even while it is waiting.

`--data-dir` or `DOLORES_BROWSER_DATA_DIR` selects an isolated host configuration. Only one bridge owns each data directory; additional MCP clients connect to its HTTP endpoint. Native host registration records the chosen directory beside its executable. Default data locations are the current user's XDG data directory on Linux, Application Support on macOS and LocalAppData on Windows.

## Tools and capabilities

Call `browser_connections` first, then choose an explicit `connection`, `tabId` and optional `frameId`. There is no process-wide current tab. Tool runtime clones share the same driver instances and mutation locks; inherited parent tools retain the same connections and state. Disconnecting a connection never quits the user's browser or closes user tabs.

```json
{"connection":"<id>","tabId":"<tab>","interactive":true}
```

Text observations use a shared Rust engine: compact `browser_snapshot`, scoped `browser_query`, and paginated `browser_read` (text/Markdown/article/table/links/form). Snapshots default to text; use `format: "json"` for nodes and `since` for bounded deltas. See [the observation contract](../../docs/browser-observations.md).

`browser_snapshot` returns document-scoped element references. Use a reference or CSS selector in subsequent operations. Open Shadow DOM is included and selectors support `host >>> descendant`. Frames have separate snapshots and reference registries. After navigation or frame replacement, take a fresh snapshot; an old reference fails with `stale_ref` and cannot alias a new element.

The Rust engine builds a **semantic DOM** snapshot, not a native accessibility tree. Snapshots report their source and truncation. Page adapters collect DOM facts; Rust owns role/name interpretation, references, validation, actionability decisions and keyboard parsing. Covered, hidden, disabled and detached elements produce explicit errors.

Profiles control tool discovery and are selected with `--profiles core,tabs,state,network,debug` or `all`. The default is `core,tabs`; local connection tools are always available. MCP discovery is paginated and every tool has a closed JSON input schema.

| Profile | Tools |
| --- | --- |
| core | navigate, back, forward, reload, snapshot, read, click, fill, type, press, check, select, hover, focus, scroll, drag, wait, screenshot, upload, dialog |
| tabs | tabs, new_tab, close_tab, activate_tab, frames, windows |
| state | cookies, local/session storage, downloads |
| network | network logs, interception, continue/abort/fulfill responses |
| debug | evaluate, console logs, emulation, PDF, raw CDP and BiDi |

| Capability | Chrome / Edge extension | Firefox extension | Firefox BiDi |
| --- | --- | --- | --- |
| Tabs, frames, DOM, forms, references | Yes | Yes | Yes |
| Browser windows and download inventory | Yes | Yes | Use extension |
| Screenshots | Viewport/full page | Active tab viewport | Viewport/full page |
| Input | Trusted CDP input in root frame; DOM mode in subframes | DOM mode, reported explicitly | Native pointer/keyboard commands; DOM form setters |
| Cookies and page storage | Yes | Yes | Yes |
| Network | CDP events and interception | Request metadata | BiDi events and interception |
| Console/evaluate/dialogs | CDP | Use BiDi | Yes |
| Emulation | CDP | Use BiDi | Supported BiDi commands; browser-version dependent |
| PDF | CDP where supported | Unsupported | Unsupported |

Raw `browser_cdp` exposes the debugger API's permitted CDP domains, including native accessibility inspection. `browser_bidi` exposes the connected Remote Agent protocol. Unsupported operations fail explicitly; they do not silently simulate successful native behavior.

### Firefox advanced control

Launch the intended Firefox profile with its Remote Agent enabled, then call `browser_connect_bidi`:

```bash
firefox --remote-debugging-port 9222
```

```json
{"url":"ws://127.0.0.1:9222/session"}
```

BiDi and extension connections are separate, explicit targets. Enabling remote debugging requires browser startup configuration; installing an extension does not enable it. Endpoints are restricted to loopback. Browser-internal privileged pages and native OS dialogs are outside ordinary extension control.

## Execution and limits

- Mutations are queued per explicit target. Reads may run concurrently. Dialog and interception responses bypass the mutation queue to unblock pending page commands.
- Requests have IDs, acceptance messages, results, cancellation and bounded deadlines. A dispatched mutation whose result is lost returns `outcome_unknown`; the host never reconnects and replays it. Inspect state before deciding whether to repeat it.
- Native Messaging uses native-endian length-prefixed JSON. Commands above 1 MiB are chunked without violating the browser's host-message limit. Bridge messages are limited to 24 MiB.
- Extension uploads accept regular absolute host paths, up to 16 MiB total per call. Rust reads the files and sends bounded payloads to the content port. BiDi uploads use the native `input.setFiles` command.
- Network/console buffers have bounded capacity and report truncation. Their notification events contain metadata, not logs. MV3 background restarts create a fresh connection; callers must query connections again and restart observation when needed.
- Screenshot results are MCP image content, without duplicating their base64 as text. PDF results carry a MIME type and base64 payload.
- A bridge does not attach a debugger to every open tab at startup. It attaches when a debugger operation requests a specific tab and detaches on connection release.

## Development checks

```bash
cargo test -p dolores-browser -p dolores-browser-mcp
cargo test -p xtask
cd apps/browser-mcp
npm ci
npm run check
npm test
npm run test:dom
npm run test:e2e
npm run test:firefox
```

Build WASM before the JavaScript tests, and extensions before the end-to-end tests. `test:dom` uses Playwright Chromium and the actual WASM engine to verify text locators, visibility/attachment waits and stale references against live DOM; install Chromium with `npx playwright install chromium`. The end-to-end tests currently run on Linux, where native-host registrations can be isolated without modifying the user's registry or browser configuration. The Chromium test uses a real extension, private profile/native-host registrations, a Rust stdio MCP process and a local fixture server. `DOLORES_BROWSER_HOST` and `DOLORES_BROWSER_EXTENSION` select previously built artifacts.

The Firefox end-to-end test covers the extension and native BiDi with another disposable profile. Set `DOLORES_FIREFOX_BINARY` to an installed Firefox executable, or install Playwright's Firefox build. `DOLORES_FIREFOX_EXTENSION` overrides the built extension directory. Tests cover trusted input, frames, upload, cookies, network interception, screenshots and cleanup when the browser disconnects. The Chromium test also copies the popup configuration before MCP startup, starts the server from that exact JSON, verifies large Native Messaging payloads and checks automatic reconnection after a server restart.

Protocol and implementation references: [Chrome debugger](https://developer.chrome.com/docs/extensions/reference/api/debugger), [Edge extension APIs](https://learn.microsoft.com/en-us/microsoft-edge/extensions/developer-guide/api-support), [Firefox API differences](https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/Chrome_incompatibilities), [Firefox Remote Agent](https://firefox-source-docs.mozilla.org/remote/Security.html), [extension WASM CSP](https://developer.mozilla.org/en-US/docs/Mozilla/Add-ons/WebExtensions/Content_Security_Policy#webassembly). The local `references/agent-browser-main` informed snapshot/reference workflow, grouped typed tools and non-replayed mutations; this implementation uses one shared executor rather than spawning a CLI for each tool call.

The shared observation fixture also verifies scoped queries, Unicode read cursors, table rows,
DOM-ref operations and snapshot deltas in Firefox extension and BiDi paths. BiDi tabs are opened
in the background by default. The Playwright-patched Firefox build can leave foreground
`browsingContext.activate` unresolved (observed in both headless and Xvfb runs); set
`DOLORES_FIREFOX_NATIVE_ACTIVATION=1` to exercise that additional path with a compatible browser.
An unresolved activation returns `outcome_unknown` and is never reported as successful or replayed.
