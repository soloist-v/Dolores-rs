<script lang="ts">
  import { untrack } from "svelte";
  import type {
    InstallerPackage,
    InstallPlan,
  } from "../../api/contracts/installations";
  import SettingsDirectoryInput from "../settings/SettingsDirectoryInput.svelte";
  let {
    installer,
    plan,
    busy,
    onPlan,
    onStart,
    onCancel,
  }: {
    installer: InstallerPackage;
    plan: InstallPlan | null;
    busy: boolean;
    onPlan: (inputs: Record<string, string>) => void;
    onStart: (plan: InstallPlan) => void;
    onCancel: () => void;
  } = $props();
  let values = $state<Record<string, string>>(
    untrack(() =>
      Object.fromEntries(
        Object.entries(installer.manifest.inputs).map(([key, field]) => [
          key,
          field.kind === "string_list"
            ? (JSON.parse(field.default ?? "[]") as string[]).join("\n")
            : (field.default ?? ""),
        ]),
      ),
    ),
  );
</script>

<form
  class="space-y-3 rounded-lg border border-zinc-800 p-3 text-xs"
  onsubmit={(event) => {
    event.preventDefault();
    if (plan) onStart(plan);
    else
      onPlan(
        Object.fromEntries(
          Object.entries(values).map(([name, value]) => [
            name,
            installer.manifest.inputs[name]?.kind === "string_list"
              ? JSON.stringify(
                  value
                    .split(/\r?\n/)
                    .map((line) => line.trim())
                    .filter(Boolean),
                )
              : value,
          ]),
        ),
      );
  }}
>
  <div class="font-medium">
    {installer.manifest.name} · {installer.manifest.version}
  </div>
  <fieldset disabled={busy} class="space-y-3">
    {#if plan}
      <p class="text-zinc-400">
        This plan runs on the connected host. It will register:
      </p>
      {#each plan.outputs as output (output.key)}
        <div class="rounded bg-zinc-900 p-2">
          <div>
            {output.kind === "environment"
              ? "Environment"
              : "Browser extension"}{output.lifetime === "forever"
              ? " · Once only"
              : ""}
          </div>
          <p class="mt-1 break-all text-zinc-400">
            {output.kind === "environment"
              ? `${output.runtime}: ${output.root}`
              : `${output.browser}: ${output.profile} · ${output.extensionId}`}
          </p>
          <code class="mt-1 block break-all text-[11px] text-zinc-500"
            >{output.key}</code
          >
        </div>
      {/each}
      {#each Object.entries(plan.inputs) as [name, value] (name)}<p
          class="break-all text-zinc-400"
        >
          {installer.manifest.inputs[name]?.label ?? name}: {value}
        </p>{/each}
    {:else}
      {#each Object.entries(installer.manifest.inputs) as [name, field] (name)}
        {#if field.kind === "directory"}
          <SettingsDirectoryInput
            label={field.label}
            value={values[name] ?? ""}
            resolvedPath=""
            onChange={(value) => (values[name] = value)}
          />
        {:else if field.kind === "string_list"}
          <label class="block"
            >{field.label}<textarea
              bind:value={values[name]}
              rows="4"
              class="mt-1 block w-full rounded border border-zinc-700 bg-zinc-950 p-2"
              placeholder={"numpy>=2\nrequests"}></textarea></label
          >
        {:else if field.kind === "choice"}
          <label class="block"
            >{field.label}<select
              required
              bind:value={values[name]}
              class="mt-1 block w-full rounded border border-zinc-700 bg-zinc-950 p-2"
            >
              <option value="" disabled>Select…</option
              >{#each field.choices as choice (choice)}<option value={choice}
                  >{choice}</option
                >{/each}
            </select></label
          >
        {:else}
          <label class="block"
            >{field.label}<input
              required
              bind:value={values[name]}
              class="mt-1 block w-full rounded border border-zinc-700 bg-zinc-950 p-2"
            /></label
          >
        {/if}
      {/each}
    {/if}
    <div class="flex justify-end gap-2">
      <button
        type="button"
        class="rounded border border-zinc-700 px-3 py-2"
        onclick={onCancel}>Cancel</button
      >
      <button type="submit" class="rounded bg-sky-600 px-3 py-2 text-white"
        >{plan ? "Start installation" : "Review installation"}</button
      >
    </div>
  </fieldset>
</form>
