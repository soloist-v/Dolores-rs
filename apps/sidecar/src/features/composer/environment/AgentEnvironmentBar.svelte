<script lang="ts">
  import type { SidecarController } from "../../../state/controller";
  import type { AgentConfiguration } from "../../../api/contracts/inputDocument";
  import { apiRequest } from "../../../api/client";
  import { watch } from "../../../lib/reactivity.svelte";
  import { errorMessage } from "../../../lib/format";
  import ComposerModelSelect from "../../settings/ComposerModelSelect.svelte";
  import { saveModelRequestFromSettings } from "../../settings/utils";
  let { app }: { app: SidecarController } = $props();
  let configuration = $state<AgentConfiguration | null>(null);
  let error = $state("");
  watch(
    () => [
      app.activeSessionId,
      app.view.name,
      app.view.name === "chat" ? app.view.session : null,
    ],
    () => {
      const id = app.view.name === "chat" ? app.view.session.id : null;
      configuration = null;
      error = "";
      if (!id) return;
      let cancelled = false;
      void apiRequest<AgentConfiguration>("get_agent_configuration", {
        request: { sessionId: id },
      })
        .then((value) => {
          if (!cancelled) configuration = value;
        })
        .catch((e) => {
          if (!cancelled) error = errorMessage(e);
        });
      return () => {
        cancelled = true;
      };
    },
  );
</script>

<div
  class="agent-environment-bar flex flex-wrap items-center gap-2 px-2 py-1 text-xs"
  aria-label="Agent configuration"
>
  {#if app.view.name === "sessions"}
    <button
      type="button"
      class="rounded border px-2 py-1"
      aria-label="Select project"
      onclick={() => app.setReferencePicker({ kind: "project" })}
      >{app.projectContext?.label ??
        app.projects.find((project) => project.isDefault)?.name ??
        "Default project"}</button
    >
    {#if app.projectContext}<button
        type="button"
        aria-label="Clear project selection"
        onclick={() => {
          app.setProjectContext(null);
          app.setNewSessionWorkspace(null);
        }}>×</button
      >{/if}
    <button
      type="button"
      class="min-w-0 truncate rounded border px-2 py-1"
      aria-label="Select workspace"
      title={app.newSessionWorkspace ??
        app.projectContext?.path ??
        "Managed workspace"}
      onclick={() => app.setReferencePicker({ kind: "workspace" })}
      >{app.newSessionWorkspace ??
        app.projectContext?.path ??
        "Managed workspace"}</button
    >
    {#if app.newSessionWorkspace}<button
        type="button"
        aria-label="Use default workspace"
        onclick={() => app.setNewSessionWorkspace(null)}>×</button
      >{/if}
  {:else if configuration}
    <span
      class="rounded border px-2 py-1"
      title={configuration.capabilities.project.reason}
      >🔒 {app.projects.find((p) => p.id === configuration?.binding.projectId)
        ?.name ?? configuration.binding.projectId}</span
    >
    <span
      class="min-w-0 truncate"
      title={configuration.capabilities.workspace.reason +
        " " +
        configuration.binding.workspace.canonicalPath}
      >{configuration.binding.workspace.canonicalPath}</span
    >
  {:else}<span>{error || "Loading environment…"}</span>{/if}
  <div class="flex-1"></div>
  <ComposerModelSelect
    models={app.settings?.models ?? []}
    providers={app.settings?.providers ?? []}
    session={app.view.name === "chat" ? app.view.session : null}
    saving={app.savingSettings}
    draftExecution={app.draftExecution}
    setDraftExecution={app.setDraftExecution}
    saveModelAdditionalParams={async (model, params) => {
      await app.saveModel(saveModelRequestFromSettings(model, params));
    }}
    setDefaultModel={app.setDefaultModel}
  />
</div>
