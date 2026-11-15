import type { SidecarController } from "../../state/controller";
import type {
  ProjectSummary,
  SessionSummary,
} from "../../api/contracts/sessions";
import type {
  ComposerReference,
  ComposerMentionOption,
  ComposerMentionState,
} from "../../api/contracts/composer";
import type { AgentConfiguration } from "../../api/contracts/inputDocument";
import { api } from "../../api/operations";
import { apiRequest } from "../../api/client";
import { normalizeDocument, hasDocumentContent } from "./document/model";
import { createResourceActions } from "./resources/actions";
import {
  findComposerMention,
  serializeProjectContext,
  normalizeDialogPaths,
} from "./utils";
import { errorMessage } from "../../lib/format";
import { isDesktop } from "../../platform/desktop";
import { chooseBrowserFiles, open } from "../../platform/dialogs";
import { applyAgentRunState } from "../../app/agentRunState";
import {
  submitAgentPlanTask,
  cancelAgentPlanTaskSubmission,
} from "../../app/agentPlanState";
import {
  completeTimelineOpen,
  timelineRequestToken,
  reconcileTimelineTail,
} from "../../app/timelineWindowState";
import type { FormEventFor } from "../../lib/dom";
export function createComposerActions(app: SidecarController) {
  const resources = createResourceActions(app);
  let pendingSubmission: {
    signature: string;
    request: import("../../api/contracts/requests").SendUserInputRequest;
  } | null = null;
  function addComposerReferences(next: ComposerReference[]) {
    void resources
      .addReferences(next)
      .catch((e) => app.setError(errorMessage(e)));
  }
  function addSessionReference(session: Pick<SessionSummary, "id" | "title">) {
    addComposerReferences([
      {
        id: crypto.randomUUID(),
        kind: "session",
        sessionId: session.id,
        label: session.title || session.id,
      },
    ]);
  }
  function addHomeSessionContext(
    _project: ProjectSummary,
    session: Pick<SessionSummary, "id" | "title" | "workspace">,
  ) {
    resources.capture();
    addSessionReference(session);
  }
  function updateComposerMention(text: string, caret: number | null) {
    const trigger = caret == null ? null : findComposerMention(text, caret);
    app.setComposerMention(trigger ? { ...trigger, activeIndex: 0 } : null);
  }
  function removeMentionTrigger(trigger: ComposerMentionState) {
    app.composerTextareaRef.current?.deleteRange(trigger.start, trigger.end);
    app.setComposerMention(null);
  }
  function selectComposerContextOption(option: ComposerMentionOption) {
    resources.capture();
    if (option.kind === "upload-picker" || option.kind === "text-picker") {
      void chooseBrowserFiles(option.kind === "text-picker" ? "text/*" : "*/*")
        .then((files) =>
          resources.addFiles(
            files,
            option.kind === "text-picker"
              ? "text_attachment"
              : "file_reference",
          ),
        )
        .catch((e) => app.setError(errorMessage(e)));
      return;
    }
    if (option.kind === "image-picker") {
      void chooseComposerImages();
      return;
    }
    app.setReferencePicker({
      kind:
        option.kind === "session-picker"
          ? "session"
          : option.kind === "directory-picker"
            ? "directory"
            : "file",
    });
  }
  function selectComposerMention(option: ComposerMentionOption) {
    if (app.composerMention) removeMentionTrigger(app.composerMention);
    selectComposerContextOption(option);
  }
  async function chooseComposerImages() {
    resources.capture();
    try {
      if (!isDesktop) {
        await resources.addFiles(await chooseBrowserFiles("image/*"));
        return;
      }
      const result = await open({
        multiple: true,
        filters: [
          { name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif"] },
        ],
      });
      await resources.addPaths(normalizeDialogPaths(result));
    } catch (e) {
      app.setError(errorMessage(e));
    }
  }
  function handleComposerPaste(event: ClipboardEvent) {
    return resources.paste(event);
  }
  function handleComposerDrop(event: DragEvent) {
    return resources.drop(event);
  }
  function handleComposerKeyDown(event: KeyboardEvent): boolean {
    if (event.isComposing || event.keyCode === 229) return false;
    if (app.composerMention) {
      if (event.key === "Escape") {
        app.setComposerMention(null);
        event.preventDefault();
        return true;
      }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        const size = app.composerMentionOptions.length;
        app.setComposerMention({
          ...app.composerMention,
          activeIndex:
            (app.composerMention.activeIndex +
              (event.key === "ArrowDown" ? 1 : -1) +
              size) %
            Math.max(1, size),
        });
        event.preventDefault();
        return true;
      }
      if (event.key === "Enter") {
        const option =
          app.composerMentionOptions[app.composerMention.activeIndex];
        if (option) selectComposerMention(option);
        event.preventDefault();
        return true;
      }
    }
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      void submitDraft({
        preventDefault() {},
      } as FormEventFor<HTMLFormElement>);
      return true;
    }
    return false;
  }
  async function submitDraft(event: FormEventFor<HTMLFormElement>) {
    event.preventDefault();
    let submittedDocument: import("../../api/contracts/inputDocument").UserDocument;
    try {
      submittedDocument = JSON.parse(
        JSON.stringify(normalizeDocument(app.composerDocument)),
      );
    } catch (error) {
      app.setError(errorMessage(error));
      return;
    }
    const submittedRevision = app.composerDocumentRevision;
    const draftId = app.composerDraftId;
    if (
      !hasDocumentContent(submittedDocument) ||
      app.composerPreparingResources ||
      app.sendingInput ||
      app.startupProgress != null ||
      app.interruptingInput ||
      (app.activeSessionId != null &&
        ["stopping", "finalizing"].includes(
          app.agentRunSnapshots[app.activeSessionId]?.state ?? "",
        )) ||
      app.composerBlockedByInput
    ) {
      return;
    }
    // Synchronous re-entrancy guard. `setSendingInput(true)` is async — by the
    // time Svelte updates the form, a second Enter (e.g. an
    // IME race on a Chinese IME, a keyboard auto-repeat, or HMR re-fire) can
    // already slip past the `composerBusy` check above and call us again.
    // A ref flips immediately, so the second invocation exits before we ever
    // hit `apiRequest`.
    if (app.submittingInputRef.current) {
      return;
    }
    app.submittingInputRef.current = true;
    const activeSessionId =
      app.view.name === "chat" ? app.view.session.id : null;
    const frozenProject = JSON.parse(
      JSON.stringify(app.projectContext),
    ) as typeof app.projectContext;
    const frozenWorkspace = app.newSessionWorkspace;
    const frozenExecution = JSON.parse(
      JSON.stringify(
        app.draftExecution ?? {
          modelId:
            app.settings?.models.find((model) => model.isDefault)?.id ??
            app.settings?.models[0]?.id ??
            "",
          modelParameters:
            app.settings?.models.find((model) => model.isDefault)
              ?.defaultAdditionalParams ?? {},
        },
      ),
    );
    const frozenRunId =
      activeSessionId && app.activeSessionRunning
        ? (app.agentRunSnapshots[activeSessionId]?.runId ?? null)
        : null;
    const startupRequestId = app.beginStartupProgress(activeSessionId);
    if (activeSessionId && !app.activeSessionRunning) {
      app.setAgentPlanState((current) => submitAgentPlanTask(current));
    }
    app.setSendingInput(true);
    app.setError(null);
    try {
      const configuration = activeSessionId
        ? await apiRequest<AgentConfiguration>("get_agent_configuration", {
            request: { sessionId: activeSessionId },
          })
        : null;
      const model = frozenExecution;
      if (!model.modelId && !configuration) throw Error("Select a model first");
      // Sending a new message means the user wants to see the resulting turn,
      // even if they previously scrolled up and disabled auto-follow.
      app.setAutoFollowRequestKey((current) => current + 1);
      const signature = JSON.stringify([
        draftId,
        submittedRevision,
        activeSessionId,
        submittedDocument,
        frozenProject,
        frozenWorkspace,
        model,
      ]);
      if (pendingSubmission?.signature !== signature) {
        pendingSubmission = {
          signature,
          request: {
            commandKey: crypto.randomUUID(),
            draftId,
            expectedConfigurationRevision: configuration?.revision ?? null,
            document: submittedDocument,
            target: activeSessionId
              ? {
                  kind: "existing",
                  sessionId: activeSessionId,
                  runId: frozenRunId,
                }
              : {
                  kind: "new",
                  binding: {
                    project:
                      serializeProjectContext(frozenProject)?.project ?? null,
                    workspaceDir: frozenWorkspace,
                  },
                  execution: model,
                },
          },
        };
      }
      const response = await api.sendUserInput({
        request: pendingSubmission.request,
      });
      pendingSubmission = null;
      if (response.run) {
        const state = response.run.state;
        const finished = state.state === "finished";
        const kind =
          state.state === "finished" ? state.outcome.intent.kind : undefined;
        app.setAgentRunSnapshots((current) =>
          applyAgentRunState(current, {
            sessionId: response.session.id,
            runId: response.run!.run_id,
            state: finished
              ? kind === "completed"
                ? "completed"
                : kind === "interrupted"
                  ? "interrupted"
                  : kind === "limited"
                    ? "limited"
                    : "failed"
              : state.state === "draining"
                ? "stopping"
                : "running",
          }),
        );
      }
      app.bindStartupProgressSession(startupRequestId, response.session.id);
      // Keep command success as an idempotent fallback for a running event
      // that raced ahead of the response or was not delivered to this window.
      app.endStartupProgress(startupRequestId);
      // The accepted input is already durable. Opening the timeline after
      // acknowledgment also covers notifications received during navigation.
      if (app.composerTargetKey !== (activeSessionId ?? "new")) {
        app.acknowledgeComposerDraft(
          activeSessionId ?? "new",
          draftId,
          submittedRevision,
        );
        return;
      }
      const wasOnHome = activeSessionId == null;
      const responseTimeline = response.timeline;
      if (wasOnHome) {
        const timelineToken = app.beginTimelineSession(response.session.id);
        app.commitTimelineWindow((current) =>
          completeTimelineOpen(
            current,
            timelineToken,
            responseTimeline,
            response.timelineOlderCursor,
          ),
        );
        app.resetStreamPreview();
      } else {
        const timelineToken = timelineRequestToken(
          app.timelineWindowRef.current,
        );
        if (timelineToken) {
          app.commitTimelineWindow((current) =>
            reconcileTimelineTail(
              current,
              timelineToken,
              responseTimeline,
              response.timelineOlderCursor,
            ),
          );
        }
        app.resetStreamPreview();
      }
      app.acknowledgeComposerDraft(
        activeSessionId ?? "new",
        draftId,
        submittedRevision,
      );
      app.setView({ name: "chat", session: response.session });
      if (
        JSON.stringify(app.projectContext) === JSON.stringify(frozenProject) &&
        app.newSessionWorkspace === frozenWorkspace
      ) {
        app.setProjectContext(null);
        app.setNewSessionWorkspace(null);
      }
      console.log("[submitDraft] pre-refresh", {
        wasOnHome,
        newSessionId: response.session.id,
        activeIdBefore: app.activeSessionIdRef.current,
      });
      if (wasOnHome) {
        await app.refreshChatSession(response.session.id, true);
        console.log("[submitDraft] post-refresh", {
          activeIdAfter: app.activeSessionIdRef.current,
        });
      }
    } catch (caught) {
      if (
        errorMessage(caught).includes("run_closing") ||
        errorMessage(caught).includes("configuration_revision_conflict")
      )
        pendingSubmission = null;
      // Surface the failure to the dev console so we can see *why* the
      // redirect to the chat view didn't happen — the `setError` banner is
      // ephemeral and easy to miss on the home screen.
      console.error("[submitDraft] send failed", caught);
      if (activeSessionId) {
        app.setAgentPlanState((current) =>
          cancelAgentPlanTaskSubmission(current),
        );
      }
      app.endStartupProgress(startupRequestId);
      app.setError(errorMessage(caught));
    } finally {
      app.submittingInputRef.current = false;
      app.setSendingInput(false);
    }
  }
  return {
    addSessionReference,
    addHomeSessionContext,
    addComposerReferences,
    updateComposerMention,
    removeMentionTrigger,
    selectComposerMention,
    selectComposerContextOption,
    chooseComposerImages,
    handleComposerPaste,
    handleComposerDrop,
    handleComposerKeyDown,
    submitDraft,
  };
}
