<script lang="ts">
  import { isSessionWindow } from "../../platform/windows";
  import AgentInputPanel from "./AgentInputPanel.svelte";
  import AgentPlanPanel from "./AgentPlanPanel.svelte";
  import { toggleAgentPlan } from "../../app/agentPlanState";
  import ComposerMentionMenu from "./ComposerMentionMenu.svelte";
  import AgentEnvironmentBar from "./environment/AgentEnvironmentBar.svelte";
  import InlineComposerEditor from "./document/InlineComposerEditor.svelte";
  import { hasDocumentContent } from "./document/model";

  import ComposerAddMenu from "./ComposerAddMenu.svelte";
  import { COMPOSER_CONTEXT_OPTIONS } from "./utils";
  import UsageIndicator from "../shell/UsageIndicator.svelte";
  import ComposerModelSelect from "../settings/ComposerModelSelect.svelte";
  import { saveModelRequestFromSettings } from "../settings/utils";
  import { CircleStop } from "@lucide/svelte";
  import { SendHorizontal } from "@lucide/svelte";
  import type { SidecarController } from "../../state/controller";
  let { app }: { app: SidecarController } = $props();
  const hasContent = $derived(hasDocumentContent(app.composerDocument));
  const showStop = $derived(app.activeSessionRunning && !hasContent);
  const runClosing = $derived(
    ["stopping", "finalizing"].includes(
      app.agentRunSnapshots[app.activeSessionId ?? ""]?.state ?? "",
    ),
  );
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

    <AgentEnvironmentBar {app} />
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

      {#key app.composerDraftId}
        <InlineComposerEditor
          document={app.composerDocument}
          draftId={app.composerDraftId}
          sessionId={app.view.name === "chat" ? app.view.session.id : null}
          placeholder={app.composerBlockedByInput
            ? "Answer the pending question to continue"
            : "Type @ to reference a resource"}
          disabled={app.composerBlockedByInput}
          onChange={app.setComposerDocument}
          onSelection={app.updateComposerMention}
          onKeyDown={app.handleComposerKeyDown}
          onPaste={app.handleComposerPaste}
          onDrop={app.handleComposerDrop}
          onEditor={(handle) => {
            app.composerTextareaRef.current = handle;
          }}
        />
      {/key}

      {#if app.composerPreparingResources}<div
          role="status"
          class="px-3 text-xs text-zinc-400"
        >
          Preparing resources…
        </div>{/if}
      <div class="flex h-9 items-center gap-1 px-2">
        <ComposerAddMenu
          options={COMPOSER_CONTEXT_OPTIONS}
          onSelect={app.selectComposerContextOption}
        ></ComposerAddMenu>

        <div class="min-w-0 flex-1"></div>

        {#if renderedView.name === "chat"}<UsageIndicator
            usage={app.latestUsage}
          ></UsageIndicator>{/if}

        {#if showStop}
          <button
            type="button"
            class="ml-1 grid size-7 shrink-0 place-items-center rounded-full bg-rose-500/90 text-white hover:bg-rose-400 disabled:opacity-60"
            title="Stop response"
            aria-label="Stop response"
            disabled={app.interruptingInput || app.sendingInput || runClosing}
            onclick={() => void app.interruptActiveSession()}
          >
            <CircleStop size={16} strokeWidth={2.5} aria-hidden="true"
            ></CircleStop>
          </button>
        {:else}<button
            type="submit"
            class="ml-1 grid size-7 shrink-0 place-items-center rounded-full bg-zinc-200 text-zinc-950 hover:bg-white disabled:cursor-wait disabled:opacity-60"
            title={app.activeSessionRunning ? "Send to current task" : "Send"}
            aria-label="Send"
            disabled={app.composerPreparingResources ||
              app.sendingInput ||
              app.startupProgress != null ||
              app.interruptingInput ||
              app.composerBlockedByInput ||
              runClosing}
          >
            <SendHorizontal size={16} strokeWidth={2.6} aria-hidden="true"
            ></SendHorizontal>
          </button>{/if}
      </div>
    </form>
  </footer>{/if}
