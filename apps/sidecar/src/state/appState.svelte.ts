import {
  emptyDocument,
  type ComposerEditorHandle,
} from "../features/composer/document/model";
import { createAgentOverviewState } from "../features/agents/overviewState.svelte";
import { isBubbleWindow } from "../platform/windows";
import type {
  UserDocument,
  ExecutionSettings,
} from "../api/contracts/inputDocument";
import type { AppTheme } from "../app/theme";
import { DEFAULT_APP_THEME } from "../app/theme";
import { readStoredAppTheme } from "../app/theme";
import type { ViewState } from "./navigation";
import type { SettingsTab } from "../api/contracts/settings";
import type { SessionSummary } from "../api/contracts/sessions";
import type { ProjectSummary } from "../api/contracts/sessions";
import type { ProjectSessionState } from "../api/contracts/sessions";
import type { ProjectCollapseOverrides } from "../app/homeProjects";
import { readProjectCollapseOverrides } from "../app/homeProjects";
import type { TimelineWindowState } from "../app/timelineWindowState";
import type { ChatItem } from "../api/contracts/chat";
import { createTimelineWindowState } from "../app/timelineWindowState";
import { selectTimelineItems } from "../app/timelineWindowState";
import type { AgentInputRequest } from "../api/contracts/sessions";
import { createAgentPlanPanelState } from "../app/agentPlanState";
import type { StreamPreview } from "../app/streamPreviewState";
import type { TimelineRefresh } from "../app/timelineRefresh";
import { DEFAULT_SESSION_PAGE_SIZE } from "../features/sessions/utils";
import type { AddProjectDraft } from "../api/contracts/composer";
import type { ComposerReference } from "../api/contracts/composer";
import type { ProjectContext } from "../api/contracts/composer";
import type { ComposerMentionState } from "../api/contracts/composer";
import type { ReferencePickerState } from "../api/contracts/composer";
import type { AgentRunSnapshots } from "../app/agentRunState";
import { isRunActive } from "../app/agentRunState";
import type { AgentRunFailureSnapshots } from "../api/contracts/sessions";
import type { ContextRecoverySnapshots } from "../app/contextRecoveryState";
import type { StartupProgress } from "../app/startupProgress";
import type { SettingsOverview } from "../api/contracts/settings";
import type { SidecarWindowState } from "../platform/contracts";
import { createHomeSessionRefresh } from "../app/homeProjects";
import { RECENT_SESSION_LIMIT } from "../features/sessions/utils";

import { buildComposerMentionOptions } from "../features/composer/utils";
import { usageFromValue } from "../features/chat/utils";
import { api } from "../api/operations";
import type { SidecarActions } from "./actionContracts";
import { applyStateUpdate, type StateUpdate } from "../lib/stateUpdate";
import { errorMessage } from "../lib/format";
class AppState {
  agentOverview = createAgentOverviewState(!isBubbleWindow);
  constructor(private getActions: () => SidecarActions) {}
  theme = $state<AppTheme>(
    (() => {
      if (typeof window === "undefined") {
        return DEFAULT_APP_THEME;
      }
      return readStoredAppTheme(window.localStorage);
    })(),
  );

  setTheme = (update: StateUpdate<AppState["theme"]>) => {
    this.theme = applyStateUpdate(this.theme, update);
  };

  view = $state<ViewState>({ name: "sessions" });

  composerDrafts = new Map<
    string,
    {
      document: UserDocument;
      id: string;
      revision: number;
      execution: ExecutionSettings | null;
    }
  >();
  get composerTargetKey() {
    return this.view.name === "chat" ? this.view.session.id : "new";
  }
  setView = (update: StateUpdate<AppState["view"]>) => {
    const next = applyStateUpdate(this.view, update);
    const key = next.name === "chat" ? next.session.id : "new";
    if (key !== this.composerTargetKey) {
      this.composerDrafts.set(this.composerTargetKey, {
        document: this.composerDocument,
        id: this.composerDraftId,
        revision: this.composerDocumentRevision,
        execution: this.draftExecution,
      });
      const draft = this.composerDrafts.get(key);
      this.composerDocument = draft?.document ?? emptyDocument();
      this.composerDraftId = draft?.id ?? crypto.randomUUID();
      this.composerDocumentRevision = draft?.revision ?? 0;
      this.draftExecution = draft?.execution ?? null;
    }
    this.view = next;
  };
  acknowledgeComposerDraft = (key: string, id: string, revision: number) => {
    if (this.composerTargetKey === key) {
      if (
        this.composerDraftId === id &&
        this.composerDocumentRevision === revision
      )
        this.resetComposerDocument();
    } else {
      const draft = this.composerDrafts.get(key);
      if (draft?.id === id && draft.revision === revision)
        this.composerDrafts.delete(key);
    }
  };

  viewRef: {
    current: ViewState;
  } = { current: this.view };

  settingsTab = $state<SettingsTab>("desktop");

  setSettingsTab = (update: StateUpdate<AppState["settingsTab"]>) => {
    this.settingsTab = applyStateUpdate(this.settingsTab, update);
  };

  sessions = $state<SessionSummary[]>([]);

  setSessions = (update: StateUpdate<AppState["sessions"]>) => {
    this.sessions = applyStateUpdate(this.sessions, update);
  };

  projects = $state<ProjectSummary[]>([]);

  setProjects = (update: StateUpdate<AppState["projects"]>) => {
    this.projects = applyStateUpdate(this.projects, update);
  };

  projectSessions = $state<Record<string, ProjectSessionState>>({});

  setProjectSessions = (update: StateUpdate<AppState["projectSessions"]>) => {
    this.projectSessions = applyStateUpdate(this.projectSessions, update);
  };

  projectSessionsRef = { current: this.projectSessions };

  projectCollapseOverrides = $state<ProjectCollapseOverrides>(
    (() => {
      if (typeof window === "undefined") {
        return {};
      }
      return readProjectCollapseOverrides(window.localStorage);
    })(),
  );

  setProjectCollapseOverrides = (
    update: StateUpdate<AppState["projectCollapseOverrides"]>,
  ) => {
    this.projectCollapseOverrides = applyStateUpdate(
      this.projectCollapseOverrides,
      update,
    );
  };

  projectCollapseOverridesRef = { current: this.projectCollapseOverrides };

  timelineWindow = $state<TimelineWindowState<ChatItem>>(
    (() => createTimelineWindowState<ChatItem>())(),
  );

  setTimelineWindowState = (
    update: StateUpdate<AppState["timelineWindow"]>,
  ) => {
    this.timelineWindow = applyStateUpdate(this.timelineWindow, update);
  };

  timelineWindowRef = { current: this.timelineWindow };

  timeline = $derived.by(() => selectTimelineItems(this.timelineWindow));

  pendingAgentInput = $state<AgentInputRequest[]>([]);

  setPendingAgentInput = (
    update: StateUpdate<AppState["pendingAgentInput"]>,
  ) => {
    this.pendingAgentInput = applyStateUpdate(this.pendingAgentInput, update);
  };

  agentPlanState = $state(createAgentPlanPanelState());

  setAgentPlanState = (update: StateUpdate<AppState["agentPlanState"]>) => {
    this.agentPlanState = applyStateUpdate(this.agentPlanState, update);
  };

  resolvingAgentInputId = $state<string | null>(null);

  setResolvingAgentInputId = (
    update: StateUpdate<AppState["resolvingAgentInputId"]>,
  ) => {
    this.resolvingAgentInputId = applyStateUpdate(
      this.resolvingAgentInputId,
      update,
    );
  };

  streamPreview = $state<StreamPreview | null>(null);

  setStreamPreview = (update: StateUpdate<AppState["streamPreview"]>) => {
    this.streamPreview = applyStateUpdate(this.streamPreview, update);
  };

  streamPreviewRef: {
    current: StreamPreview | null;
  } = { current: null };

  streamPreviewGenerationRef = { current: 0 };

  query = $state("");

  setQuery = (update: StateUpdate<AppState["query"]>) => {
    this.query = applyStateUpdate(this.query, update);
  };

  sessionPageSize = $state(DEFAULT_SESSION_PAGE_SIZE);

  setSessionPageSize = (update: StateUpdate<AppState["sessionPageSize"]>) => {
    this.sessionPageSize = applyStateUpdate(this.sessionPageSize, update);
  };

  sessionPageSizeLoaded = $state(false);

  setSessionPageSizeLoaded = (
    update: StateUpdate<AppState["sessionPageSizeLoaded"]>,
  ) => {
    this.sessionPageSizeLoaded = applyStateUpdate(
      this.sessionPageSizeLoaded,
      update,
    );
  };

  loadingProjects = $state(true);

  setLoadingProjects = (update: StateUpdate<AppState["loadingProjects"]>) => {
    this.loadingProjects = applyStateUpdate(this.loadingProjects, update);
  };

  addProjectDraft = $state<AddProjectDraft | null>(null);

  setAddProjectDraft = (update: StateUpdate<AppState["addProjectDraft"]>) => {
    this.addProjectDraft = applyStateUpdate(this.addProjectDraft, update);
  };

  projectWorkspaceCandidate = $state<ProjectSummary | null>(null);

  setProjectWorkspaceCandidate = (
    update: StateUpdate<AppState["projectWorkspaceCandidate"]>,
  ) => {
    this.projectWorkspaceCandidate = applyStateUpdate(
      this.projectWorkspaceCandidate,
      update,
    );
  };

  creatingProject = $state(false);

  setCreatingProject = (update: StateUpdate<AppState["creatingProject"]>) => {
    this.creatingProject = applyStateUpdate(this.creatingProject, update);
  };

  resourcePreparations = $state<Record<string, number>>({});
  beginResourcePreparation = (id: string) => {
    this.resourcePreparations = {
      ...this.resourcePreparations,
      [id]: (this.resourcePreparations[id] ?? 0) + 1,
    };
  };
  finishResourcePreparation = (id: string) => {
    const next = { ...this.resourcePreparations };
    if (next[id] > 1) next[id]--;
    else delete next[id];
    this.resourcePreparations = next;
  };
  composerDocument = $state<UserDocument>(emptyDocument());
  composerDraftId = $state<string>(crypto.randomUUID());
  composerDocumentRevision = $state(0);
  composerPreparingResources = $derived(
    (this.resourcePreparations[this.composerDraftId] ?? 0) > 0,
  );
  draftExecution = $state<ExecutionSettings | null>(null);
  setDraftExecution = (value: ExecutionSettings | null) => {
    this.draftExecution = value;
  };
  get draft() {
    return this.composerDocument.body;
  }
  setDraft = (update: StateUpdate<string>) => {
    this.setComposerDocument({
      ...this.composerDocument,
      body: applyStateUpdate(this.composerDocument.body, update),
    });
  };
  setComposerDocument = (document: UserDocument) => {
    if (JSON.stringify(this.composerDocument) !== JSON.stringify(document))
      this.composerDocumentRevision++;
    this.composerDocument = document;
  };
  resetComposerDocument = () => {
    this.composerDocument = emptyDocument();
    this.composerDraftId = crypto.randomUUID();
    this.composerDocumentRevision = 0;
  };

  projectContext = $state<ProjectContext | null>(null);

  setProjectContext = (update: StateUpdate<AppState["projectContext"]>) => {
    this.projectContext = applyStateUpdate(this.projectContext, update);
  };

  newSessionWorkspace = $state<string | null>(null);

  setNewSessionWorkspace = (
    update: StateUpdate<AppState["newSessionWorkspace"]>,
  ) => {
    this.newSessionWorkspace = applyStateUpdate(
      this.newSessionWorkspace,
      update,
    );
  };

  composerMention = $state<ComposerMentionState | null>(null);

  setComposerMention = (update: StateUpdate<AppState["composerMention"]>) => {
    this.composerMention = applyStateUpdate(this.composerMention, update);
  };

  referencePicker = $state<ReferencePickerState | null>(null);

  setReferencePicker = (update: StateUpdate<AppState["referencePicker"]>) => {
    this.referencePicker = applyStateUpdate(this.referencePicker, update);
  };

  loadingSessions = $state(true);

  setLoadingSessions = (update: StateUpdate<AppState["loadingSessions"]>) => {
    this.loadingSessions = applyStateUpdate(this.loadingSessions, update);
  };

  dedicatedSessionUnavailable = $state(false);

  setDedicatedSessionUnavailable = (
    update: StateUpdate<AppState["dedicatedSessionUnavailable"]>,
  ) => {
    this.dedicatedSessionUnavailable = applyStateUpdate(
      this.dedicatedSessionUnavailable,
      update,
    );
  };

  loadingTimeline = $derived(this.timelineWindow.initialStatus === "loading");

  loadingOlderTimeline = $derived(
    this.timelineWindow.olderStatus === "loading",
  );

  hasOlderTimeline = $derived(this.timelineWindow.olderCursor != null);

  sendingInput = $state(false);

  setSendingInput = (update: StateUpdate<AppState["sendingInput"]>) => {
    this.sendingInput = applyStateUpdate(this.sendingInput, update);
  };

  interruptingInput = $state(false);

  setInterruptingInput = (
    update: StateUpdate<AppState["interruptingInput"]>,
  ) => {
    this.interruptingInput = applyStateUpdate(this.interruptingInput, update);
  };

  stoppingSessionId = $state<string | null>(null);

  setStoppingSessionId = (
    update: StateUpdate<AppState["stoppingSessionId"]>,
  ) => {
    this.stoppingSessionId = applyStateUpdate(this.stoppingSessionId, update);
  };

  resumingSessionId = $state<string | null>(null);

  setResumingSessionId = (
    update: StateUpdate<AppState["resumingSessionId"]>,
  ) => {
    this.resumingSessionId = applyStateUpdate(this.resumingSessionId, update);
  };

  autoFollowRequestKey = $state(0);

  setAutoFollowRequestKey = (
    update: StateUpdate<AppState["autoFollowRequestKey"]>,
  ) => {
    this.autoFollowRequestKey = applyStateUpdate(
      this.autoFollowRequestKey,
      update,
    );
  };

  agentRunSnapshots = $state<AgentRunSnapshots>({});

  setAgentRunSnapshots = (
    update: StateUpdate<AppState["agentRunSnapshots"]>,
  ) => {
    this.agentRunSnapshots = applyStateUpdate(this.agentRunSnapshots, update);
  };

  agentRunFailures = $state<AgentRunFailureSnapshots>({});

  setAgentRunFailures = (update: StateUpdate<AppState["agentRunFailures"]>) => {
    this.agentRunFailures = applyStateUpdate(this.agentRunFailures, update);
  };

  childSessionOffset = $state(0);

  setChildSessionOffset = (
    update: StateUpdate<AppState["childSessionOffset"]>,
  ) => {
    this.childSessionOffset = applyStateUpdate(this.childSessionOffset, update);
  };

  sessionViewRefreshKey = $state(0);

  setSessionViewRefreshKey = (
    update: StateUpdate<AppState["sessionViewRefreshKey"]>,
  ) => {
    this.sessionViewRefreshKey = applyStateUpdate(
      this.sessionViewRefreshKey,
      update,
    );
  };

  contextRecoverySnapshots = $state<ContextRecoverySnapshots>({});

  setContextRecoverySnapshots = (
    update: StateUpdate<AppState["contextRecoverySnapshots"]>,
  ) => {
    this.contextRecoverySnapshots = applyStateUpdate(
      this.contextRecoverySnapshots,
      update,
    );
  };

  startupProgress = $state<StartupProgress | null>(null);

  setStartupProgress = (update: StateUpdate<AppState["startupProgress"]>) => {
    this.startupProgress = applyStateUpdate(this.startupProgress, update);
  };

  visibleStartupRequestId = $state<number | null>(null);

  setVisibleStartupRequestId = (
    update: StateUpdate<AppState["visibleStartupRequestId"]>,
  ) => {
    this.visibleStartupRequestId = applyStateUpdate(
      this.visibleStartupRequestId,
      update,
    );
  };

  settings = $state<SettingsOverview | null>(null);

  setSettings = (update: StateUpdate<AppState["settings"]>) => {
    this.settings = applyStateUpdate(this.settings, update);
  };

  loadingSettings = $state(false);

  setLoadingSettings = (update: StateUpdate<AppState["loadingSettings"]>) => {
    this.loadingSettings = applyStateUpdate(this.loadingSettings, update);
  };

  savingSettings = $state(false);

  setSavingSettings = (update: StateUpdate<AppState["savingSettings"]>) => {
    this.savingSettings = applyStateUpdate(this.savingSettings, update);
  };

  sidecarWindowState = $state<SidecarWindowState | null>(null);

  setSidecarWindowState = (
    update: StateUpdate<AppState["sidecarWindowState"]>,
  ) => {
    this.sidecarWindowState = applyStateUpdate(this.sidecarWindowState, update);
  };

  sidecarWindowStateRef: {
    current: SidecarWindowState | null;
  } = { current: null };

  bubbleTransitionRef = { current: false };

  restoringWindowStateRef = { current: false };

  windowSaveTimerRef: {
    current: number | null;
  } = { current: null };

  composerTextareaRef: { current: ComposerEditorHandle | null } = {
    current: null,
  };

  sessionMenu = $state<{
    x: number;
    y: number;
    session: SessionSummary;
  } | null>(null);

  setSessionMenu = (update: StateUpdate<AppState["sessionMenu"]>) => {
    this.sessionMenu = applyStateUpdate(this.sessionMenu, update);
  };

  deleteSessionCandidate = $state<SessionSummary | null>(null);

  setDeleteSessionCandidate = (
    update: StateUpdate<AppState["deleteSessionCandidate"]>,
  ) => {
    this.deleteSessionCandidate = applyStateUpdate(
      this.deleteSessionCandidate,
      update,
    );
  };

  deleteWorkspace = $state(false);

  setDeleteWorkspace = (update: StateUpdate<AppState["deleteWorkspace"]>) => {
    this.deleteWorkspace = applyStateUpdate(this.deleteWorkspace, update);
  };

  renameSessionCandidate = $state<SessionSummary | null>(null);

  setRenameSessionCandidate = (
    update: StateUpdate<AppState["renameSessionCandidate"]>,
  ) => {
    this.renameSessionCandidate = applyStateUpdate(
      this.renameSessionCandidate,
      update,
    );
  };

  renameSessionTitle = $state("");

  setRenameSessionTitle = (
    update: StateUpdate<AppState["renameSessionTitle"]>,
  ) => {
    this.renameSessionTitle = applyStateUpdate(this.renameSessionTitle, update);
  };

  pendingTruncate = $state<ChatItem | null>(null);

  setPendingTruncate = (update: StateUpdate<AppState["pendingTruncate"]>) => {
    this.pendingTruncate = applyStateUpdate(this.pendingTruncate, update);
  };

  truncating = $state(false);

  setTruncating = (update: StateUpdate<AppState["truncating"]>) => {
    this.truncating = applyStateUpdate(this.truncating, update);
  };

  error = $state<string | null>(null);

  setError = (update: StateUpdate<AppState["error"]>) => {
    this.error = applyStateUpdate(this.error, update);
  };

  activeSessionIdRef: {
    current: string | null;
  } = { current: null };

  agentControlsRequestRef = { current: 0 };

  eventRefreshTimerRef: {
    current: number | null;
  } = { current: null };

  eventRefreshInFlightRef = { current: false };

  sessionPageSizeRef = { current: DEFAULT_SESSION_PAGE_SIZE };

  sessionQueryRef = { current: "" };

  homeSessionRefresh = $state(
    (() =>
      createHomeSessionRefresh<SessionSummary, ProjectSummary>({
        recentLimit: RECENT_SESSION_LIMIT,
        getQuery: () => this.sessionQueryRef.current,
        getPageSize: () => this.sessionPageSizeRef.current,
        getCollapseOverrides: () => this.projectCollapseOverridesRef.current,
        getPages: () => this.projectSessionsRef.current,
        setPages: (update) =>
          this.getActions().commitProjectSessionPages(update),
        setSessions: this.setSessions,
        setProjects: this.setProjects,
        setLoading: (loading) => {
          this.setLoadingSessions(loading);
          this.setLoadingProjects(loading);
        },
        setError: this.setError,
        errorMessage,
        listSessions: (request) => api.listSessions({ request }),
        listProjects: () => api.listProjects(),
      }))(),
  );

  pendingSessionRefreshRef = { current: false };

  pendingSessionSummaryRefreshRef: {
    current: string | null;
  } = { current: null };

  pendingChatRefreshRef: {
    current: TimelineRefresh | null;
  } = { current: null };

  pendingStreamPreviewRefreshRef: {
    current: string | null;
  } = { current: null };

  submittingInputRef = { current: false };

  startupRequestSequenceRef = { current: 0 };

  composerBusyRef = { current: false };

  dedicatedSessionLoadRef = { current: 0 };

  activeSessionId = $derived(
    this.view.name === "chat" ? this.view.session.id : null,
  );

  composerMentionOptions = $derived.by(() =>
    buildComposerMentionOptions(this.composerMention?.query ?? ""),
  );

  activeSessionRunning = $derived(
    this.activeSessionId
      ? isRunActive(
          this.timelineWindow.run,
          this.agentRunSnapshots[this.activeSessionId],
        )
      : false,
  );

  composerBusy = $derived(
    this.sendingInput ||
      this.activeSessionRunning ||
      this.startupProgress != null,
  );

  composerBlockedByInput = $derived(
    this.pendingAgentInput.length > 0 && !this.activeSessionRunning,
  );

  latestUsage = $derived(
    this.view.name === "chat"
      ? usageFromValue(this.view.session.latestUsage)
      : null,
  );

  title = $derived(
    this.view.name === "sessions"
      ? "Sessions"
      : this.view.name === "agents"
        ? "Background agents"
        : this.view.name === "chat"
          ? this.view.session.title
          : this.view.name === "sessionManagement"
            ? "Session management"
            : this.view.name === "childTimeline"
              ? this.view.child.title
              : "",
  );
}
export function createAppState(getActions: () => SidecarActions) {
  return new AppState(getActions);
}
