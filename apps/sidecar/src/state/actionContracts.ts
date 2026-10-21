import type { SessionSummary } from "../api/contracts/sessions";
import type { ProjectSummary } from "../api/contracts/sessions";
import type { ProjectSessionState } from "../api/contracts/sessions";
import type { TimelineWindowState } from "../app/timelineWindowState";
import type { ChatItem } from "../api/contracts/chat";
import type { TimelineRequestToken } from "../app/timelineWindowState";
import type { TimelineOlderRequestToken } from "../app/timelineWindowState";
import type { StreamPreview } from "../app/streamPreviewState";
import type { AddProjectDraft } from "../api/contracts/composer";
import type { ComposerReference } from "../api/contracts/composer";
import type { ComposerMentionState } from "../api/contracts/composer";
import type { DataChangedNotification } from "../api/contracts/events";
import type { SaveDesktopSettingsRequest } from "../api/contracts/settings";
import type { SaveConfigSettingsRequest } from "../api/contracts/settings";
import type { SaveCoreConfigRequest } from "../api/contracts/settings";
import type { SaveProviderRequest } from "../api/contracts/settings";
import type { SaveModelRequest } from "../api/contracts/settings";
import type { SaveMcpServerRequest } from "../api/contracts/settings";
import type { McpServerSettings } from "../api/contracts/settings";
import type { WindowPoint } from "../platform/contracts";
import type { ComposerAttachmentKind } from "../api/contracts/composer";

import type { ComposerMentionOption } from "../api/contracts/composer";
import type { KeyboardEventFor } from "../lib/dom";
import type { ClipboardEventFor } from "../lib/dom";
import type { CompositionEventFor } from "../lib/dom";
import type { FormEventFor } from "../lib/dom";
export interface SidecarActions {
  commitProjectSessionPages(
    update: (
      current: Record<string, ProjectSessionState>,
    ) => Record<string, ProjectSessionState>,
  ): void;
  commitTimelineWindow(
    update: (
      current: TimelineWindowState<ChatItem>,
    ) => TimelineWindowState<ChatItem>,
  ): TimelineWindowState<ChatItem>;
  beginTimelineSession(sessionId: string): TimelineRequestToken;
  ownsTimelineRequest(token: TimelineRequestToken): boolean;
  clearTimelineSession(): void;
  beginOlderTimelineRequest(): TimelineOlderRequestToken | null;
  commitStreamPreview(next: StreamPreview | null): void;
  resetStreamPreview(): void;
  beginStartupProgress(sessionId: string | null): number;
  bindStartupProgressSession(requestId: number, sessionId: string): void;
  endStartupProgress(requestId: number): void;
  restoreSidecarWindowState(): Promise<void>;
  setupSidecarWindowStatePersistence(): Promise<() => void>;
  scheduleSidecarWindowStateSave(mode: "main" | "bubble"): void;
  saveSidecarWindowState(mode: "main" | "bubble"): Promise<void>;
  refreshAgentControls(sessionId: string): Promise<void>;
  answerAgentInput(
    requestId: string,
    answer: Record<string, string>,
  ): Promise<void>;
  cancelAgentInput(requestId: string): Promise<void>;
  scheduleDataChangedRefresh(changed: DataChangedNotification): void;
  flushDataChangedRefresh(): Promise<void>;
  refreshSessions(): Promise<void>;
  loadMoreProjectSessions(projectId: string, reset?: boolean): Promise<void>;
  toggleProjectGroup(project: ProjectSummary): void;
  confirmHomeProjectWorkspace(project: ProjectSummary, workspace: string): void;
  addSessionReference(session: Pick<SessionSummary, "id" | "title">): void;
  addHomeSessionContext(
    project: ProjectSummary,
    session: Pick<SessionSummary, "id" | "title" | "workspace">,
  ): void;
  beginAddProject(): void;
  saveNewProject(draft: AddProjectDraft): Promise<void>;
  restoreSessionPageSize(): Promise<void>;
  refreshStreamPreview(sessionId: string, silent: boolean): Promise<void>;
  refreshChatSession(
    sessionId: string,
    silent: boolean,
    changedConversationIds?: ReadonlySet<number>,
  ): Promise<void>;
  refreshActiveSessionSummary(
    sessionId: string,
    silent: boolean,
  ): Promise<void>;
  openSession(session: SessionSummary): Promise<void>;
  openSessionInNewWindow(session: SessionSummary): Promise<void>;
  dragSessionInNewWindow(session: SessionSummary): Promise<boolean>;
  finishSessionDetach(session: SessionSummary): void;
  loadOlderTimeline(session: SessionSummary): Promise<ChatItem[]>;
  openSessionWorkspaceWith(
    session: SessionSummary,
    openerId: string,
  ): Promise<void>;
  deleteSession(
    session: SessionSummary,
    removeWorkspace: boolean,
  ): Promise<void>;
  renameSession(session: SessionSummary, title: string): Promise<void>;
  openSettings(): Promise<void>;
  refreshSettingsOverview(showLoading: boolean): Promise<void>;
  saveDesktopSettings(request: SaveDesktopSettingsRequest): Promise<void>;
  saveConfigSettings(request: SaveConfigSettingsRequest): Promise<void>;
  saveCoreConfig(request: SaveCoreConfigRequest): Promise<void>;
  saveProvider(request: SaveProviderRequest): Promise<boolean>;
  deleteProvider(id: string): Promise<boolean>;
  saveModel(request: SaveModelRequest): Promise<boolean>;
  deleteModel(id: string): Promise<boolean>;
  setDefaultModel(id: string): Promise<void>;
  saveMcpServer(request: SaveMcpServerRequest): Promise<void>;
  installMcpServer(): Promise<boolean>;
  deleteMcpServer(server: McpServerSettings): Promise<void>;
  saveRule(request: { id: number; rule: string }): Promise<void>;
  deleteRule(id: number): Promise<void>;
  setMcpServerEnabled(
    server: McpServerSettings,
    enabled: boolean,
  ): Promise<void>;
  enterBubbleMode(anchor?: WindowPoint): Promise<void>;
  exitBubbleMode(): Promise<void>;
  addPathAttachments(
    paths: string[],
    forcedKind?: ComposerAttachmentKind,
  ): void;
  addClipboardImageAttachments(files: globalThis.File[]): void;
  removeAttachment(id: string): void;
  clearAttachments(): void;
  addComposerReferences(next: ComposerReference[]): void;
  removeComposerReference(id: string): void;
  clearComposerReferences(): void;
  updateComposerMention(text: string, caret: number | null): void;
  removeMentionTrigger(
    trigger: ComposerMentionState,
    restoreComposerFocus?: boolean,
  ): void;
  selectComposerMention(option: ComposerMentionOption): void;
  selectComposerContextOption(option: ComposerMentionOption): void;
  chooseComposerImages(): Promise<void>;
  handleComposerPaste(event: ClipboardEventFor<HTMLTextAreaElement>): void;
  handleCompositionStart(): void;
  handleCompositionEnd(event: CompositionEventFor<HTMLTextAreaElement>): void;
  handleComposerKeyDown(event: KeyboardEventFor<HTMLTextAreaElement>): void;
  submitDraft(event: FormEventFor<HTMLFormElement>): Promise<void>;
  interruptActiveSession(): Promise<void>;
  stopSessionAgent(session: SessionSummary): Promise<void>;
  handleResumeSession(): Promise<void>;
  handleConfirmTruncate(item: ChatItem): Promise<void>;
}
