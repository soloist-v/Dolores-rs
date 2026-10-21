<script lang="ts">
  import { isSessionWindow } from "../../platform/windows";
  import AgentInputPanel from "./AgentInputPanel.svelte";
  import AgentPlanPanel from "./AgentPlanPanel.svelte";
  import { toggleAgentPlan } from "../../app/agentPlanState";
  import ComposerMentionMenu from "./ComposerMentionMenu.svelte";
  import ComposerReferenceTray from "./ComposerReferenceTray.svelte";
  import AttachmentTray from "./AttachmentTray.svelte";
  import ComposerAddMenu from "./ComposerAddMenu.svelte";
  import { COMPOSER_CONTEXT_OPTIONS } from "./utils";
  import UsageIndicator from "../shell/UsageIndicator.svelte";
  import ComposerModelSelect from "../settings/ComposerModelSelect.svelte";
  import { saveModelRequestFromSettings } from "../settings/utils";
  import { CircleStop } from "@lucide/svelte";
  import { SendHorizontal } from "@lucide/svelte";
  import type { SidecarController } from "../../state/controller";
  let { app }: { app: SidecarController } = $props();
</script>

{#if app.view.name === "chat" || (!isSessionWindow && app.view.name === "sessions")}{@const renderedView =
    app.view}
  <footer class="sidecar-composer-footer shrink-0 p-2">
    {#if renderedView.name === "chat" && app.pendingAgentInput.length > 0}<div
        class="mb-2 space-y-2"
      >
        {#each app.pendingAgentInput as request (request.id)}<AgentInputPanel
            {request}
            resolving={app.resolvingAgentInputId === request.id}
            onAnswer={(answer) => void app.answerAgentInput(request.id, answer)}
            onCancel={() => void app.cancelAgentInput(request.id)}
          ></AgentInputPanel>{/each}
      </div>{/if}

    {#if renderedView.name === "chat" && app.agentPlanState.visible && app.agentPlanState.plan}<AgentPlanPanel
        plan={app.agentPlanState.plan}
        collapsed={app.agentPlanState.collapsed}
        terminalState={app.agentPlanState.terminalState}
        onToggle={() =>
          app.setAgentPlanState((current) => toggleAgentPlan(current))}
      ></AgentPlanPanel>{/if}

    <form
      class="sidecar-composer relative rounded-lg bg-zinc-900 transition-shadow"
      onsubmit={app.submitDraft}
    >
      {#if app.composerMention}<ComposerMentionMenu
          activeIndex={Math.min(
            app.composerMention.activeIndex,
            Math.max(0, app.composerMentionOptions.length - 1),
          )}
          options={app.composerMentionOptions}
          query={app.composerMention.query}
          onActiveIndexChange={(activeIndex) =>
            app.setComposerMention((current) =>
              current ? { ...current, activeIndex } : current,
            )}
          onSelect={(option) => void app.selectComposerMention(option)}
        ></ComposerMentionMenu>{/if}

      <ComposerReferenceTray
        showProjectPicker={renderedView.name === "sessions"}
        project={renderedView.name === "sessions" ? app.projectContext : null}
        references={app.references}
        openProjectPicker={() => app.setReferencePicker({ kind: "project" })}
        removeProject={() => {
          app.setProjectContext(null);
          app.setNewSessionWorkspace(null);
        }}
        removeReference={app.removeComposerReference}
      ></ComposerReferenceTray>

      <AttachmentTray
        attachments={app.attachments}
        removeAttachment={app.removeAttachment}
      ></AttachmentTray>

      <textarea
        bind:this={app.composerTextareaRef.current}
        class="min-h-16 max-h-48 w-full resize-none overflow-y-hidden bg-transparent px-3 py-2 text-sm outline-none placeholder:text-zinc-500"
        placeholder={app.composerBlockedByInput
          ? "Answer the pending question to continue"
          : renderedView.name === "chat"
            ? "Reply to this session... Type @ to add context"
            : "Start a new task... Type @ to add context"}
        disabled={app.composerBlockedByInput}
        value={app.draft}
        oninput={(event) => {
          app.setDraft(event.currentTarget.value);
          app.updateComposerMention(
            event.currentTarget.value,
            event.currentTarget.selectionStart,
          );
        }}
        onselect={(event) =>
          app.updateComposerMention(
            event.currentTarget.value,
            event.currentTarget.selectionStart,
          )}
        onblur={() => window.setTimeout(() => app.setComposerMention(null), 0)}
        onkeydown={app.handleComposerKeyDown}
        oncompositionstart={app.handleCompositionStart}
        oncompositionend={app.handleCompositionEnd}
        onpaste={app.handleComposerPaste}></textarea>

      <div class="flex h-9 items-center gap-1 px-2">
        <ComposerAddMenu
          options={renderedView.name === "sessions"
            ? COMPOSER_CONTEXT_OPTIONS
            : COMPOSER_CONTEXT_OPTIONS.filter(
                (option) => option.kind !== "project-picker",
              )}
          onSelect={app.selectComposerContextOption}
        ></ComposerAddMenu>

        <div class="min-w-0 flex-1"></div>

        {#if renderedView.name === "chat"}<UsageIndicator
            usage={app.latestUsage}
          ></UsageIndicator>{/if}

        <ComposerModelSelect
          models={app.settings?.models ?? []}
          providers={app.settings?.providers ?? []}
          session={renderedView.name === "chat" ? renderedView.session : null}
          saving={app.savingSettings}
          saveModelAdditionalParams={async (model, params) => {
            await app.saveModel(saveModelRequestFromSettings(model, params));
          }}
          setDefaultModel={app.setDefaultModel}
        ></ComposerModelSelect>

        <button
          type={app.composerBusy || app.composerBlockedByInput
            ? "button"
            : "submit"}
          class={app.composerBusy
            ? "ml-1 grid size-7 shrink-0 place-items-center rounded-full bg-rose-500/90 text-white hover:bg-rose-400 disabled:cursor-wait disabled:opacity-60"
            : "ml-1 grid size-7 shrink-0 place-items-center rounded-full bg-zinc-200 text-zinc-950 hover:bg-white disabled:cursor-wait disabled:opacity-60"}
          title={app.composerBusy
            ? app.interruptingInput
              ? "Stopping"
              : app.activeSessionRunning
                ? "Stop response"
                : "Starting response"
            : app.composerBlockedByInput
              ? "Waiting for your answer"
              : "Send"}
          aria-label={app.composerBusy
            ? "Stop response"
            : app.composerBlockedByInput
              ? "Waiting for answer"
              : "Send"}
          disabled={app.interruptingInput ||
            (app.composerBusy && !app.activeSessionRunning) ||
            (!app.composerBusy && app.composerBlockedByInput)}
          onclick={app.activeSessionRunning
            ? () => void app.interruptActiveSession()
            : undefined}
        >
          {#if app.composerBusy}<CircleStop
              size={16}
              strokeWidth={2.5}
              aria-hidden="true"
            ></CircleStop>{:else}<SendHorizontal
              size={16}
              strokeWidth={2.6}
              aria-hidden="true"
            ></SendHorizontal>{/if}
        </button>
      </div>
    </form>
  </footer>{/if}
