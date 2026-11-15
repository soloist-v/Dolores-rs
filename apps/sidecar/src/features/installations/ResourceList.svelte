<script lang="ts">
  import type {
    InstalledResource,
    RuntimeKind,
  } from "../../api/contracts/installations";
  let {
    bundled,
    resources,
    defaults,
    busy,
    onDefault,
    onRemove,
    onRename,
  }: {
    bundled?: {
      pythonVersion: string;
      nodeVersion: string;
      uvVersion: string;
    } | null;
    resources: InstalledResource[];
    defaults: Partial<Record<RuntimeKind, string>>;
    busy: boolean;
    onDefault: (runtime: RuntimeKind, id: string) => void;
    onRemove: (resource: InstalledResource) => void;
    onRename: (id: string, name: string) => void;
  } = $props();
  let editing = $state<string | null>(null);
  let draftName = $state("");
</script>

<div class="space-y-2 text-xs">
  <p class="text-zinc-500">
    Python scripts use workspace/.venv. JavaScript and TypeScript use bundled
    Node.js. External defaults apply to MCP and PowerShell. Brush and Lua are
    embedded.
  </p>
  {#if bundled}
    <article
      aria-label="Built-in runtimes"
      class="rounded-lg border border-zinc-500/25 p-3"
    >
      <p class="font-medium">Built-in runtimes — ready to use</p>
      <p class="mt-1 opacity-70">
        Python {bundled.pythonVersion} · Node.js {bundled.nodeVersion} · uv {bundled.uvVersion}
      </p>
      <p class="mt-1 opacity-70">
        Python environments are created automatically per workspace. No
        installer or default selection is required.
      </p>
    </article>
  {/if}
  {#each ["node", "python", "uv", "powershell", "lua"] as runtime}
    <p class="text-zinc-500">
      {runtime}: {defaults[runtime as RuntimeKind]
        ? (resources.find(
            (resource) => resource.id === defaults[runtime as RuntimeKind],
          )?.name ?? "Unavailable")
        : bundled && ["node", "python", "uv"].includes(runtime)
          ? "Bundled runtime"
          : "No default selected"}
    </p>
  {/each}
  {#each resources as resource (resource.id)}
    <article
      aria-label={resource.name}
      class="space-y-2 rounded-lg border border-zinc-800 p-3"
    >
      <div class="flex items-start justify-between gap-2">
        <div class="min-w-0">
          <div class="break-words font-medium text-zinc-200">
            {resource.name}
          </div>
          <div class="mt-1 text-zinc-500">
            {resource.kind === "environment"
              ? resource.runtime
              : resource.browser} · {resource.version}
          </div>
        </div>
        <div class="flex shrink-0 gap-2">
          <button
            type="button"
            disabled={busy}
            class="text-zinc-400"
            onclick={() => {
              editing = resource.id;
              draftName = resource.name;
            }}>Rename</button
          >
          {#if resource.kind === "environment"}
            <button
              type="button"
              disabled={busy || defaults[resource.runtime] === resource.id}
              class="text-sky-400 disabled:text-zinc-500"
              onclick={() => {
                if (resource.kind === "environment")
                  onDefault(resource.runtime, resource.id);
              }}
              >{defaults[resource.runtime] === resource.id
                ? "Default"
                : "Set default"}</button
            >
          {/if}
          <button
            type="button"
            disabled={busy}
            class="text-zinc-400 disabled:opacity-50"
            onclick={() => onRemove(resource)}>Remove</button
          >
        </div>
      </div>
      {#if editing === resource.id}<form
          class="flex gap-2"
          onsubmit={(event) => {
            event.preventDefault();
            onRename(resource.id, draftName);
            editing = null;
          }}
        >
          <input
            aria-label="Resource name"
            required
            bind:value={draftName}
            class="min-w-0 flex-1 rounded border border-zinc-700 bg-zinc-950 px-2 py-1"
          />
          <button type="submit" disabled={busy} class="text-sky-400"
            >Save</button
          ><button type="button" onclick={() => (editing = null)}>Cancel</button
          >
        </form>{/if}
      <code class="block break-all text-[11px] text-zinc-500"
        >{resource.kind === "environment"
          ? resource.root
          : resource.profile}</code
      >
      {#if resource.kind === "environment"}<p class="text-[11px] text-zinc-500">
          Commands: {Object.keys(resource.commands).join(", ")}
        </p>{:else}<p class="break-all text-[11px] text-zinc-500">
          {resource.extensionId} · {resource.installationMethod}
        </p>{/if}
    </article>
  {:else}<p class="py-5 text-center text-zinc-500">
      No external resources. Add an existing environment or import a custom
      installer if needed.
    </p>{/each}
</div>
