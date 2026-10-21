import type { SidecarActions } from "../../state/actionContracts";
import type {
  SessionSummary,
  ProjectSummary,
} from "../../api/contracts/sessions";
import { errorMessage } from "../../lib/format";
import {
  createAttachmentId,
  serializeAttachments,
  serializeReferences,
  revokeAttachmentPreview,
  isImagePath,
  fileNameFromPath,
  mimeFromPath,
  composerReferenceKey,
  MAX_COMPOSER_REFERENCES,
  findComposerMention,
  normalizeDialogPaths,
  serializeProjectContext,
} from "./utils";
import { hydrateToolIcons, clearToolIconCache } from "../chat/utils";
import type {
  ComposerReference,
  ComposerMentionState,
  ComposerAttachmentKind,
  ComposerMentionOption,
} from "../../api/contracts/composer";
import {
  completeTimelineOpen,
  timelineRequestToken,
  reconcileTimelineTail,
} from "../../app/timelineWindowState";
import type {
  CompositionEventFor,
  KeyboardEventFor,
  ClipboardEventFor,
  FormEventFor,
} from "../../lib/dom";
import { api } from "../../api/operations";
import type { SidecarController } from "../../state/controller";
import { isDesktop } from "../../platform/desktop";
import { chooseBrowserFiles, open } from "../../platform/dialogs";
import { projectContextFromSession } from "../../app/homeProjects";
import {
  submitAgentPlanTask,
  cancelAgentPlanTaskSubmission,
} from "../../app/agentPlanState";
export function createComposerActions(
  app: SidecarController,
): Pick<
  SidecarActions,
  | "addSessionReference"
  | "handleCompositionStart"
  | "handleCompositionEnd"
  | "addHomeSessionContext"
  | "addPathAttachments"
  | "addClipboardImageAttachments"
  | "removeAttachment"
  | "clearAttachments"
  | "addComposerReferences"
  | "removeComposerReference"
  | "clearComposerReferences"
  | "updateComposerMention"
  | "removeMentionTrigger"
  | "selectComposerMention"
  | "selectComposerContextOption"
  | "chooseComposerImages"
  | "handleComposerPaste"
  | "handleComposerKeyDown"
  | "submitDraft"
> {
  function addSessionReference(session: Pick<SessionSummary, "id" | "title">) {
    app.addComposerReferences([
      {
        id: createAttachmentId(),
        kind: "session",
        label: session.title || session.id,
        sessionId: session.id,
      },
    ]);
  }

  function handleCompositionStart() {
    app.composingRef.current = true;
    app.setComposerMention(null);
  }

  function handleCompositionEnd(
    event: CompositionEventFor<HTMLTextAreaElement>,
  ) {
    app.composingRef.current = false;
    app.updateComposerMention(
      event.currentTarget.value,
      event.currentTarget.selectionStart,
    );
  }

  function addHomeSessionContext(
    project: ProjectSummary,
    session: Pick<SessionSummary, "id" | "title" | "workspace">,
  ) {
    app.setProjectContext(projectContextFromSession(project, session));
    app.setNewSessionWorkspace(session.workspace.trim() || null);
    app.addSessionReference(session);
    window.requestAnimationFrame(() =>
      app.composerTextareaRef.current?.focus(),
    );
  }

  function addPathAttachments(
    paths: string[],
    forcedKind?: ComposerAttachmentKind,
  ) {
    if (paths.length === 0) {
      return;
    }
    const next = paths.map((path) => {
      const kind = forcedKind ?? (isImagePath(path) ? "image" : "file");
      return {
        id: createAttachmentId(),
        kind,
        source: "path" as const,
        label: fileNameFromPath(path),
        mime: mimeFromPath(path),
        path,
      };
    });
    app.setAttachments((current) => [...current, ...next]);
  }

  function addClipboardImageAttachments(files: globalThis.File[]) {
    if (files.length === 0) {
      return;
    }
    const next = files.map((file, index) => ({
      id: createAttachmentId(),
      kind: "image" as const,
      source: "clipboard" as const,
      label: file.name || `pasted-image-${index + 1}.png`,
      mime: file.type || "image/png",
      previewUrl: URL.createObjectURL(file),
      file,
    }));
    app.setAttachments((current) => [...current, ...next]);
  }

  function removeAttachment(id: string) {
    app.setAttachments((current) => {
      const removed = current.find((attachment) => attachment.id === id);
      if (removed) {
        revokeAttachmentPreview(removed);
      }
      return current.filter((attachment) => attachment.id !== id);
    });
  }

  function clearAttachments() {
    app.setAttachments((current) => {
      for (const attachment of current) {
        revokeAttachmentPreview(attachment);
      }
      return [];
    });
  }

  function addComposerReferences(next: ComposerReference[]) {
    if (next.length === 0) {
      return;
    }
    app.setReferences((current) => {
      const keys = new Set(current.map(composerReferenceKey));
      const unique = next.filter((reference) => {
        const key = composerReferenceKey(reference);
        if (keys.has(key)) {
          return false;
        }
        keys.add(key);
        return true;
      });
      const available = Math.max(0, MAX_COMPOSER_REFERENCES - current.length);
      if (unique.length > available) {
        app.setError(
          `At most ${MAX_COMPOSER_REFERENCES} context references are allowed.`,
        );
      }
      return [...current, ...unique.slice(0, available)];
    });
  }

  function removeComposerReference(id: string) {
    app.setReferences((current) =>
      current.filter((reference) => reference.id !== id),
    );
  }

  function clearComposerReferences() {
    app.setReferences([]);
    app.setComposerMention(null);
  }

  function updateComposerMention(text: string, caret: number | null) {
    if (app.composingRef.current || caret == null) {
      app.setComposerMention(null);
      return;
    }
    const trigger = findComposerMention(text, caret);
    if (!trigger) {
      app.setComposerMention(null);
      return;
    }
    app.setComposerMention({
      ...trigger,
      activeIndex: 0,
    });
  }

  function removeMentionTrigger(
    trigger: ComposerMentionState,
    restoreComposerFocus = true,
  ) {
    app.setDraft(
      (current) =>
        `${current.slice(0, trigger.start)}${current.slice(trigger.end)}`,
    );
    app.setComposerMention(null);
    if (!restoreComposerFocus) {
      return;
    }
    window.requestAnimationFrame(() => {
      const textarea = app.composerTextareaRef.current;
      textarea?.focus();
      textarea?.setSelectionRange(trigger.start, trigger.start);
    });
  }

  function selectComposerMention(option: ComposerMentionOption) {
    const trigger = app.composerMention;
    if (!trigger) {
      return;
    }
    // In-app pickers own focus after opening. Restoring the composer on the
    // next frame would override their auto-focused search field.
    app.removeMentionTrigger(trigger, option.kind === "image-picker");
    app.selectComposerContextOption(option);
  }

  function selectComposerContextOption(option: ComposerMentionOption) {
    if (option.kind === "image-picker") {
      void app.chooseComposerImages();
      return;
    }
    if (option.kind === "project-picker") {
      if (app.view.name === "sessions") {
        app.setReferencePicker({ kind: "project" });
      }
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

  async function chooseComposerImages() {
    if (!isDesktop) {
      await addClipboardImageAttachments(await chooseBrowserFiles("image/*"));
      return;
    }
    const selected = await open({
      filters: [
        {
          name: "Images",
          extensions: ["png", "jpg", "jpeg", "webp", "gif", "svg"],
        },
      ],
      multiple: true,
    });
    app.addPathAttachments(normalizeDialogPaths(selected), "image");
  }

  function handleComposerPaste(event: ClipboardEventFor<HTMLTextAreaElement>) {
    const imageFiles = Array.from(event.clipboardData?.items ?? [])
      .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
      .map((item) => item.getAsFile())
      .filter((file): file is globalThis.File => file != null);
    app.addClipboardImageAttachments(imageFiles);
  }

  function handleComposerKeyDown(event: KeyboardEventFor<HTMLTextAreaElement>) {
    if (event.isComposing || app.composingRef.current) {
      return;
    }
    if (app.composerMention) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const direction = event.key === "ArrowDown" ? 1 : -1;
        app.setComposerMention((current) => {
          if (!current || app.composerMentionOptions.length === 0) {
            return current;
          }
          const activeIndex =
            (current.activeIndex +
              direction +
              app.composerMentionOptions.length) %
            app.composerMentionOptions.length;
          return { ...current, activeIndex };
        });
        return;
      }
      if (
        (event.key === "Enter" || event.key === "Tab") &&
        app.composerMentionOptions.length > 0
      ) {
        event.preventDefault();
        const option =
          app.composerMentionOptions[
            Math.min(
              app.composerMention.activeIndex,
              app.composerMentionOptions.length - 1,
            )
          ];
        void app.selectComposerMention(option);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        app.setComposerMention(null);
        return;
      }
    }
    if (event.key !== "Enter" || event.shiftKey) {
      return;
    }
    // Block submission during IME composition. Relying on
    // `event.isComposing` alone is not enough — on some
    // Chinese IMEs (and on some Chromium versions on Windows) the
    // candidate-pick Enter fires with `isComposing === false`, which
    // used to leak through and submit the still-empty draft.
    event.preventDefault();
    event.currentTarget.form?.requestSubmit();
  }

  async function submitDraft(event: FormEventFor<HTMLFormElement>) {
    event.preventDefault();
    const input = app.draft.trim();
    if (
      (!input && app.attachments.length === 0 && app.references.length === 0) ||
      app.composerBusy ||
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
    const startupRequestId = app.beginStartupProgress(activeSessionId);
    if (activeSessionId) {
      app.setAgentPlanState((current) => submitAgentPlanTask(current));
    }
    app.setSendingInput(true);
    app.setError(null);
    try {
      const serializedAttachments = await serializeAttachments(app.attachments);
      // Sending a new message means the user wants to see the resulting turn,
      // even if they previously scrolled up and disabled auto-follow.
      app.setAutoFollowRequestKey((current) => current + 1);
      if (activeSessionId) {
        clearToolIconCache(activeSessionId);
      }
      const response = await api.sendUserInput({
        request: {
          sessionId: activeSessionId,
          text: app.draft,
          sessionContext:
            activeSessionId == null
              ? serializeProjectContext(app.projectContext)
              : null,
          workspaceDir:
            activeSessionId == null ? app.newSessionWorkspace : null,
          attachments: serializedAttachments,
          references: serializeReferences(app.references),
        },
      });
      app.bindStartupProgressSession(startupRequestId, response.session.id);
      // Keep command success as an idempotent fallback for a running event
      // that raced ahead of the response or was not delivered to this window.
      app.endStartupProgress(startupRequestId);
      // `send_user_input` returns before the agent has actually persisted the
      // user message to the conversation store (the actor does it
      // asynchronously). The home-page path was previously jumping into the
      // chat view with an empty timeline and never refreshing it — the
      // `data-changed` events that *do* fire from the persistence actor get
      // ignored because `activeSessionId` is still `null` while we sit on the
      // home screen. Force a follow-up refresh so the freshly persisted user
      // bubble (and the assistant's reply once it lands) shows up.
      const wasOnHome = activeSessionId == null;
      const responseTimeline = await hydrateToolIcons(response.timeline);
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
      app.setView({ name: "chat", session: response.session });
      app.setDraft("");
      app.clearAttachments();
      app.clearComposerReferences();
      app.setProjectContext(null);
      app.setNewSessionWorkspace(null);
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
    handleCompositionStart,
    handleCompositionEnd,
    addHomeSessionContext,
    addPathAttachments,
    addClipboardImageAttachments,
    removeAttachment,
    clearAttachments,
    addComposerReferences,
    removeComposerReference,
    clearComposerReferences,
    updateComposerMention,
    removeMentionTrigger,
    selectComposerMention,
    selectComposerContextOption,
    chooseComposerImages,
    handleComposerPaste,
    handleComposerKeyDown,
    submitDraft,
  };
}
