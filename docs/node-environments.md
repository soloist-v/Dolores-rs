# Node.js environments

Open **Settings → MCP → Manage Node.js environments** to add, edit or remove an environment and select the default.

- The list and default start empty. There is no legacy migration or automatic system PATH detection.
- Adding or installing an environment does not select it as default. An explicit selection is required before starting a Node.js MCP server.
- Existing environments accept an installation root, its executable directory, or a node executable. Validation requires working node, npm and npx from the same installation.
- The built-in installer accepts a target directory and registers the installed version's executable directory. Later installations cannot retarget an earlier entry through fnm's default alias.
- Removing an entry preserves installation files. Removing the default clears the selection and requires choosing another default.

The list is stored atomically in `node-environments.json` under the configured data home. Each entry contains an ID, name, executable directory, source, and detected versions. `defaultId` is nullable. Paths under the application executable directory use `${exe_dir}/…`; external paths remain absolute.

MCP process creation resolves node, npm and npx against the current default, including commands configured with absolute Node.js paths. The selected executable directory is prepended to the child process's PATH so npm/npx scripts and subprocesses use the same node. Changing the default applies to newly started processes; running processes keep their environment.

The implementation is split across:

- `dolores-infra/src/node`: persistence, path resolution and child process environment selection.
- `dolores-server/src/api/node.rs`: environment operations, installer progress and broadcast invalidations.
- `apps/sidecar/src/api/node.ts`: transport-independent frontend API.
- `apps/sidecar/src/features/node`: list, form and installation progress components.

Clients subscribe before querying the initial list. Mutations broadcast a lightweight `node_environments` data-change event, and clients query the list again. Reconnection also refreshes the list. Environment changes queue MCP catalog discovery to recover from a previously missing or invalid default.
