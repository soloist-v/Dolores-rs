import {
  ClipboardEvent as ReactClipboardEvent,
  CompositionEvent as ReactCompositionEvent,
  FormEvent,
  KeyboardEvent as ReactKeyboardEvent,
  MouseEvent as ReactMouseEvent,
  PointerEvent as ReactPointerEvent,
  ReactNode,
  CSSProperties,
  isValidElement,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { Virtuoso, type VirtuosoHandle } from "react-virtuoso";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  LogicalSize,
  PhysicalPosition,
  PhysicalSize,
  Window,
  getCurrentWindow,
  monitorFromPoint,
} from "@tauri-apps/api/window";
import {
  ArrowLeft,
  ArrowDown,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Check,
  CheckCircle2,
  Circle,
  CircleAlert,
  CircleHelp,
  CirclePause,
  CircleStop,
  Copy,
  Edit3,
  Eye,
  File,
  FlaskConical,
  Folder,
  FolderPlus,
  Home,
  Image,
  List,
  LoaderCircle,
  MessageSquare,
  MessageSquarePlus,
  Minus,
  Moon,
  OctagonMinus,
  PackageOpen,
  PanelRightOpen,
  Plus,
  RefreshCw,
  Save,
  SendHorizontal,
  Server,
  Settings,
  Shirt,
  SlidersHorizontal,
  Sparkles,
  Square,
  Star,
  Sun,
  Terminal,
  Trash2,
  UsersRound,
  Wrench,
  Code2,
  FolderOpen,
  GitBranch,
  X,
} from "lucide-react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import renderMathInElement from "katex/contrib/auto-render";
import "katex/dist/katex.min.css";
import Lightbox from "yet-another-react-lightbox";
import Zoom from "yet-another-react-lightbox/plugins/zoom";
import "yet-another-react-lightbox/styles.css";
import appIcon from "../assets/icon.png";
import { applyAgentRunState } from "./agentRunState";
import type {
  AgentRunSnapshots,
  AgentRunStateNotification,
} from "./agentRunState";
import {
  applyAgentPlanRefresh,
  applyAgentPlanRunState,
  cancelAgentPlanTaskSubmission,
  createAgentPlanPanelState,
  hideCompletedAgentPlan,
  submitAgentPlanTask,
  toggleAgentPlan,
} from "./agentPlanState";
import type { AgentPlan } from "./agentPlanState";
import {
  applyContextRecoveryState,
  clearContextRecovery,
} from "./contextRecoveryState";
import type {
  ContextRecoveryNotification,
  ContextRecoverySnapshot,
  ContextRecoverySnapshots,
} from "./contextRecoveryState";
import { shouldShowContinue } from "./continuationState";
import { parseMcpServersImport } from "./mcpImport";
import type { ImportedMcpServer } from "./mcpImport";
import {
  applyMcpState,
  applySessionStart,
  bindStartupSession,
  createStartupProgress,
  finishStartupForRun,
  finishStartupRequest,
  finishStartupForSession,
} from "./startupProgress";
import type {
  McpStateNotification,
  SessionStartNotification,
  StartupProgress,
} from "./startupProgress";
import { mergeStreamPreviewDelta } from "./streamPreviewState";
import type { StreamPreview } from "./streamPreviewState";
import { timelineItemKey } from "./timelineItemKey";
import {
  beginTimelineOlder,
  beginTimelineOpen,
  completeTimelineOlder,
  completeTimelineOpen,
  createTimelineWindowState,
  failTimelineOlder,
  failTimelineOpen,
  reconcileTimelineEntries,
  reconcileTimelineTail,
  replaceTimelineAfterTruncate,
  resetTimelineWindow,
  selectTimelineItems,
  timelineRequestToken,
  type TimelineOlderRequestToken,
  type TimelineRequestToken,
  type TimelineWindowEntry,
  type TimelineWindowState,
} from "./timelineWindowState";
import { toolEmojiFromMetadata } from "./toolEmoji";
import {
  selectToolIcon,
  toolOriginFromMetadata,
  toolOriginKey,
  toolStatusIndicator,
  type ToolIcon,
  type ToolIconCatalogEntry,
  type ToolOrigin,
} from "./toolPresentation";
import { visibleSettingsTabCount } from "./settingsTabLayout";
import { insertWorkspaceCommandPath } from "./workspaceOpenerInput";
import {
  hasPassedSessionDetachThreshold,
  isScreenPointOutsideBounds,
} from "./sessionDetachDrag";
import {
  PROJECT_COLLAPSE_STORAGE_KEY,
  appendUniqueById,
  projectContextFromProject,
  projectContextFromSession,
  projectContextWithWorkspace,
  projectIsCollapsed,
  readProjectCollapseOverrides,
  reconcileProjectSessionPages,
  sortHomeProjects,
  type ExistingProjectContext,
  type ProjectCollapseOverrides,
} from "./homeProjects";
import {
  DEFAULT_APP_THEME,
  THEME_STORAGE_KEY,
  readStoredAppTheme,
  type AppTheme,
} from "./theme";

const DEFAULT_SESSION_PAGE_SIZE = 10;
const RECENT_SESSION_LIMIT = 10;
const COMPOSER_MIN_HEIGHT = 64;
const COMPOSER_MAX_HEIGHT = 192;
const CHILD_SESSION_PAGE_SIZE = 20;
const SUBAGENT_CONVERSATION_PAGE_SIZE = 50;
const DATA_CHANGED_EVENT = "sidecar://data-changed";
const AGENT_RUN_ERROR_EVENT = "sidecar://agent-run-error";
const AGENT_COMPLETION_ERROR_EVENT = "sidecar://agent-completion-error";
const AGENT_RUN_STATE_EVENT = "sidecar://agent-run-state";
const MCP_STATE_EVENT = "sidecar://mcp-state";
const CONTEXT_RECOVERY_EVENT = "sidecar://context-recovery";
const SESSION_START_EVENT = "sidecar://session-start";
// Top-down (ChatGPT-style) timeline: earliest message sits at the top of the
// viewport and the newest message plus any in-flight stream preview sticks to
// the bottom. Older pages are fetched lazily when the user scrolls toward the
// top of the conversation.

type SettingsTab = "desktop" | "agents" | "models" | "mcp" | "rules";

const SETTINGS_TABS: ReadonlyArray<{ id: SettingsTab; label: string }> = [
  { id: "desktop", label: "Desktop" },
  { id: "agents", label: "Agents" },
  { id: "models", label: "Models" },
  { id: "mcp", label: "MCP" },
  { id: "rules", label: "Rules" },
];

type SessionStatus =
  | "ready"
  | "running"
  | "completed"
  | "error"
  | "stopped"
  | "interrupted"
  | "shutdown"
  | "runtime_stopped"
  | "unknown";

type AgentLiveStatus = "alive" | "dead";

type SessionSummary = {
  id: string;
  projectId: string;
  title: string;
  workspace: string;
  updatedAt: string;
  status: SessionStatus;
  agentLiveStatus: AgentLiveStatus;
  preview: string;
  currentModelId?: string | null;
  modelAdditionalParams?: Record<string, unknown>;
  latestUsage?: Record<string, unknown> | null;
};

type SessionPage = {
  items: SessionSummary[];
  offset: number;
  hasMore: boolean;
};

type ChildSessionSummary = SessionSummary & {
  agentKind: string;
  currentModelId: string;
};

type ChildSessionPage = {
  items: ChildSessionSummary[];
  offset: number;
  hasMore: boolean;
};

type DataEntityKind =
  | "sessionList"
  | "session"
  | "timeline"
  | "chatItem"
  | "streamChunk"
  | "stream_chunk"
  | "toolCall"
  | "model"
  | "settings"
  | "agent_input"
  | "agent_plan"
  | "tool_directory";

type DataChangedNotification = {
  sessionId?: string | null;
  runId?: string | null;
  entityKind: DataEntityKind;
  entityId?: string | null;
  seq?: number | null;
  reason?: string | null;
};

type AgentInputOption = {
  label: string;
  description: string;
};

type AgentInputQuestion = {
  id: string;
  header: string;
  question: string;
  options: AgentInputOption[];
};

type AgentInputRequest = {
  id: string;
  session_id: string;
  run_id: string;
  tool_call_id: string;
  questions: AgentInputQuestion[];
  answer?: Record<string, string> | null;
  status: "pending" | "answered" | "canceled" | "expired" | "interrupted";
  created_at: string;
  resolved_at?: string | null;
  expires_at?: string | null;
};

type AgentRunErrorNotification = {
  sessionId: string;
  error: AgentRunError;
};

type AgentCompletionErrorNotification = AgentRunErrorNotification & {
  retryCount: number;
};

type AgentRunError = {
  type:
    | "contextLimitExceeded"
    | "streamCancel"
    | "maxTurnsIllegal"
    | "logMessageError"
    | "addUserMessageError"
    | "addSyntheticUserMessageError"
    | "prepareError"
    | "updateLastExtDataError"
    | "completionError";
  message: string;
  estimatedTokens?: number | null;
  limitTokens?: number | null;
  origin?: string;
  detail?: string;
};

// Failure state is deliberately renderer-only. It provides a useful timeline
// entry until the next run starts, without adding transient rows to history.
type AgentRunFailureSnapshots = Record<string, AgentRunError>;

type ChatItem = {
  id: number;
  sessionId: string;
  itemSeq: number;
  ts: string;
  kind: string;
  role?: string | null;
  content: string;
  /// Optional thinking / reasoning text produced before the assistant's
  /// final answer. Rendered as a collapsible "thinking" block in the UI so
  /// it doesn't get concatenated into the visible reply.
  reasoning?: string | null;
  status: string;
  toolCallId?: string | null;
  toolCallDbId?: number | null;
  metadata?: Record<string, unknown> | null;
  toolIcons?: ToolIcon[];
};

const toolIconCache = new Map<string, Map<string, ToolIcon[]>>();
const toolIconCacheGeneration = new Map<string, number>();

function clearToolIconCache(sessionId: string) {
  toolIconCache.delete(sessionId);
  toolIconCacheGeneration.set(sessionId, (toolIconCacheGeneration.get(sessionId) ?? 0) + 1);
}

async function hydrateToolIcons(items: ChatItem[]): Promise<ChatItem[]> {
  const missingBySession = new Map<string, Map<string, ToolOrigin>>();
  for (const item of items) {
    if (item.kind !== "tool" || !item.sessionId) {
      continue;
    }
    const origin = toolOriginFromMetadata(item.metadata, item.toolCallId);
    const originKey = origin ? toolOriginKey(origin) : null;
    if (!origin || !originKey || toolIconCache.get(item.sessionId)?.has(originKey)) {
      continue;
    }
    const origins = missingBySession.get(item.sessionId) ?? new Map<string, ToolOrigin>();
    origins.set(toolOriginKey(origin), origin);
    missingBySession.set(item.sessionId, origins);
  }

  await Promise.all(
    [...missingBySession].map(async ([sessionId, origins]) => {
      const generation = toolIconCacheGeneration.get(sessionId) ?? 0;
      const sessionCache = toolIconCache.get(sessionId) ?? new Map<string, ToolIcon[]>();
      // Reserve every requested origin before crossing the IPC boundary so
      // overlapping timeline refreshes do not issue the same query twice.
      for (const originKey of origins.keys()) {
        sessionCache.set(originKey, []);
      }
      toolIconCache.set(sessionId, sessionCache);
      try {
        const entries = await invoke<ToolIconCatalogEntry[]>("query_tool_icons", {
          request: { sessionId, origins: [...origins.values()] },
        });
        if ((toolIconCacheGeneration.get(sessionId) ?? 0) !== generation) {
          return;
        }
        for (const entry of entries) {
          sessionCache.set(toolOriginKey(entry.origin), entry.icons);
        }
      } catch (error) {
        if ((toolIconCacheGeneration.get(sessionId) ?? 0) === generation) {
          for (const originKey of origins.keys()) {
            sessionCache.delete(originKey);
          }
          if (sessionCache.size === 0) {
            toolIconCache.delete(sessionId);
          }
        }
        console.warn("Failed to load tool icons", { sessionId, error });
      }
    }),
  );

  return items.map((item) => {
    const origin = toolOriginFromMetadata(item.metadata, item.toolCallId);
    if (!origin) {
      return item;
    }
    const icons = toolIconCache.get(item.sessionId)?.get(toolOriginKey(origin));
    return icons ? { ...item, toolIcons: icons } : item;
  });
}

type ChatPage = {
  items: ChatItem[];
  total: number;
  page: number;
  pageSize: number;
  hasMore: boolean;
};

type ChatTimelinePage = {
  items: ChatItem[];
  olderCursor: string | null;
};

type ChatTimelineEntry = {
  conversationId: number;
  items: ChatItem[];
};

type UserContentRenderPart =
  | { kind: "text"; text: string; imageMeta?: ImageAttachmentMeta; raw: unknown }
  | { kind: "image"; src?: string; label: string; mediaType?: string; raw: unknown }
  | { kind: "audio"; src?: string; label: string; mediaType?: string; raw: unknown }
  | { kind: "video"; src?: string; label: string; mediaType?: string; raw: unknown }
  | {
      kind: "document";
      src?: string;
      label: string;
      mediaType?: string;
      text?: string;
      raw: unknown;
    }
  | { kind: "other"; label: string; text: string; raw: unknown };

type ImageAttachmentMeta = {
  imageId?: string;
  label?: string;
  mime?: string;
  source?: string;
  sourceKind?: string;
  status?: string;
  origin?: string;
  toolName?: string;
  toolCallId?: string;
  description?: string;
};

type UsageMetrics = {
  inputTokens?: number;
  outputTokens?: number;
  totalTokens?: number;
  cachedInputTokens?: number;
  cacheCreationInputTokens?: number;
  toolUsePromptTokens?: number;
  reasoningTokens?: number;
  maxContextTokens?: number;
  maxCompletionTokens?: number;
  remainingContextTokens?: number;
  remainingContextPercent?: number;
};

type ToolCall = {
  id: number;
  sessionId: string;
  runId: string;
  itemId: number;
  toolCallId: string;
  turn?: number | null;
  toolName: string;
  args: unknown;
  metadata: Record<string, unknown>;
  resultText?: string | null;
  status: string;
  startedAt: string;
  finishedAt?: string | null;
};

type SubagentInfo = {
  childId: string;
  sessionDbPath: string;
  conversationPath: string;
};

type ComposerAttachmentKind = "image" | "file";

type ComposerAttachmentSource = "clipboard" | "path";

type ComposerAttachment = {
  id: string;
  kind: ComposerAttachmentKind;
  source: ComposerAttachmentSource;
  label: string;
  mime?: string;
  path?: string;
  previewUrl?: string;
  file?: File;
};

type SendAttachment = {
  kind: ComposerAttachmentKind;
  source: ComposerAttachmentSource;
  label: string;
  mime?: string;
  path?: string;
  dataBase64?: string;
};

type ComposerReferenceKind = "session" | "file" | "directory";

type ComposerReference = {
  id: string;
  kind: ComposerReferenceKind;
  label: string;
  sessionId?: string;
  path?: string;
};

type ProjectContext =
  | ExistingProjectContext
  | {
      kind: "draft";
      label: string;
      path: string;
    };

type ProjectSummary = {
  id: string;
  name: string;
  rootPath?: string | null;
  isDefault: boolean;
  latestSessionUpdatedAt?: string | null;
};

type ProjectSessionState = {
  items: SessionSummary[];
  hasMore: boolean;
  loading: boolean;
  loaded: boolean;
  query: string;
  error?: string;
};

type AddProjectDraft = {
  name: string;
  path: string;
};

type SendSessionContext = {
  project:
    | { kind: "existing"; projectId: string }
    | { kind: "draft"; name: string; rootPath: string };
};

type SendReference = Omit<ComposerReference, "id">;

type ComposerMentionState = {
  start: number;
  end: number;
  query: string;
  activeIndex: number;
};

type ComposerMentionOption =
  | { kind: "project-picker"; id: "project-picker"; label: string; detail: string }
  | { kind: "image-picker"; id: "image-picker"; label: string; detail: string }
  | { kind: "file-picker"; id: "file-picker"; label: string; detail: string }
  | { kind: "directory-picker"; id: "directory-picker"; label: string; detail: string }
  | { kind: "session-picker"; id: "session-picker"; label: string; detail: string };

const COMPOSER_CONTEXT_OPTIONS: ComposerMentionOption[] = [
  {
    kind: "project-picker",
    id: "project-picker",
    label: "Projects",
    detail: "Choose where this task belongs",
  },
  {
    kind: "session-picker",
    id: "session-picker",
    label: "Sessions",
    detail: "Reference another conversation",
  },
  {
    kind: "image-picker",
    id: "image-picker",
    label: "Images",
    detail: "Attach one or more images",
  },
  {
    kind: "file-picker",
    id: "file-picker",
    label: "Files",
    detail: "Choose one or more files",
  },
  {
    kind: "directory-picker",
    id: "directory-picker",
    label: "Folders",
    detail: "Choose one or more directories",
  },
];

type SessionReferenceRow = {
  id: string;
  projectId: string;
  title: string;
  workspace: string;
  updatedAt: string;
};

type SessionReferencePage = {
  items: SessionReferenceRow[];
  offset: number;
  hasMore: boolean;
};

type ReferenceDirectoryEntry = {
  name: string;
  path: string;
  kind: "file" | "directory";
  size?: number | null;
  modifiedAt?: string | null;
};

type ReferenceDirectoryPage = {
  currentPath: string;
  parentPath?: string | null;
  entries: ReferenceDirectoryEntry[];
  offset: number;
  hasMore: boolean;
};

type ReferencePickerState = { kind: "project" | "session" | "file" | "directory" };

type SendUserInputResponse = {
  session: SessionSummary;
  sessions: SessionSummary[];
  timeline: ChatItem[];
  timelineOlderCursor: string | null;
  status: string;
  finalAnswer?: string | null;
};

type SessionModelSettings = {
  modelId?: string | null;
  modelAdditionalParams: Record<string, unknown>;
};

type DeleteSessionResult = {
  deleted: boolean;
  cleanupErrors: string[];
};

type SettingsOverview = {
  dataHome: string;
  dataHomeResolved: string;
  logDirectory: string;
  logDirectoryResolved: string;
  globalStopHotkey: string;
  sessionPageSize: number;
  workspaceOpeners: WorkspaceOpenersSettings;
  desktopSettingsPath: string;
  configYamlPath: string;
  configYaml: string;
  configSettings: ConfigSettings;
  coreConfig: CoreConfigSettings;
  providerTemplates: ProviderTemplate[];
  providers: ProviderSettings[];
  models: ModelSettings[];
  mcpServers: McpServerSettings[];
  rules: RuleSettings[];
};

type SessionResourceKind = "mcp_server";
type SessionManagementTab = "resources" | "childSessions";
type SessionManagementOrigin = "sessions" | "chat";
type SessionRuleEffect = "include" | "exclude";

type SessionResourceRule = {
  targetId: string;
  effect: SessionRuleEffect;
};

type SessionResourceItem = {
  id: string;
  name: string;
  details: string;
  globallyAvailable: boolean;
};

type SessionResourceSettings = {
  mcpRules: SessionResourceRule[];
  mcpServers: SessionResourceItem[];
};

type WorkspaceOpenerKind = "fileManager" | "command";

type WorkspaceOpenerSettings = {
  id: string;
  label: string;
  kind: WorkspaceOpenerKind;
  command: string;
  args: string[];
  icon: string;
  enabled: boolean;
};

type WorkspaceOpenersSettings = {
  defaultId: string;
  items: WorkspaceOpenerSettings[];
};

type WorkspaceIconCatalogEntry = {
  value: string;
  label: string;
  dataUrl: string;
};

const BUILTIN_WORKSPACE_ICONS: ReadonlyArray<{ value: string; label: string }> = [
  { value: "folder", label: "Folder" },
  { value: "terminal", label: "Terminal" },
  { value: "code", label: "Code editor" },
  { value: "linux", label: "Linux / WSL" },
  { value: "app", label: "Application" },
];

let workspaceIconCatalogCache: WorkspaceIconCatalogEntry[] | null = null;
let workspaceIconCatalogRequest: Promise<WorkspaceIconCatalogEntry[]> | null = null;
const workspaceIconCatalogListeners = new Set<(entries: WorkspaceIconCatalogEntry[]) => void>();

function publishWorkspaceIconCatalog(entries: WorkspaceIconCatalogEntry[]) {
  workspaceIconCatalogCache = entries;
  for (const listener of workspaceIconCatalogListeners) {
    listener(entries);
  }
}

function loadWorkspaceIconCatalog(): Promise<WorkspaceIconCatalogEntry[]> {
  if (workspaceIconCatalogCache) {
    return Promise.resolve(workspaceIconCatalogCache);
  }
  if (!workspaceIconCatalogRequest) {
    workspaceIconCatalogRequest = invoke<WorkspaceIconCatalogEntry[]>(
      "list_workspace_opener_icons",
    )
      .then((entries) => {
        const remembered = workspaceIconCatalogCache ?? [];
        const merged = [
          ...entries,
          ...remembered.filter(
            (entry) => !entries.some((loaded) => loaded.value === entry.value),
          ),
        ];
        publishWorkspaceIconCatalog(merged);
        return merged;
      })
      .catch(() => {
        publishWorkspaceIconCatalog([]);
        return [];
      })
      .finally(() => {
        workspaceIconCatalogRequest = null;
      });
  }
  return workspaceIconCatalogRequest;
}

function rememberWorkspaceIcon(entry: WorkspaceIconCatalogEntry) {
  const entries = workspaceIconCatalogCache ?? [];
  publishWorkspaceIconCatalog([
    ...entries.filter((existing) => existing.value !== entry.value),
    entry,
  ]);
}

function useWorkspaceIconCatalog(): WorkspaceIconCatalogEntry[] {
  const [entries, setEntries] = useState(workspaceIconCatalogCache ?? []);
  useEffect(() => {
    workspaceIconCatalogListeners.add(setEntries);
    void loadWorkspaceIconCatalog();
    return () => {
      workspaceIconCatalogListeners.delete(setEntries);
    };
  }, []);
  return entries;
}

type SaveDesktopSettingsRequest = {
  dataHome: string;
  globalStopHotkey: string;
  logDirectory: string;
  sessionPageSize: number;
  workspaceOpeners: WorkspaceOpenersSettings;
};

type CoreConfigSettings = {
  mainModelId: string;
  recoveryModelId: string;
  subagentModelId: string;
};

type SaveCoreConfigRequest = CoreConfigSettings;

type RuleSettings = {
  id: number;
  rule: string;
};

type ConfigSettings = {
  agentModelId: string;
  agentRules: string[];
  toolsManifests: string[];
  commandTimeoutMaxMs: string;
};

type SaveConfigSettingsRequest = ConfigSettings;

type ProviderSettings = {
  id: string;
  name: string;
  iconDataUrl: string | null;
  baseUrl: string;
  key: string;
  hasKey: boolean;
  apiProtocol: ApiProtocol;
};

type ApiProtocol =
  | "open_ai_responses"
  | "open_ai_chat_completions"
  | "anthropic_messages";

const API_PROTOCOL_OPTIONS: Array<{ value: ApiProtocol; label: string }> = [
  { value: "open_ai_responses", label: "OpenAI Responses API" },
  { value: "open_ai_chat_completions", label: "OpenAI Chat Completions API" },
  { value: "anthropic_messages", label: "Anthropic Messages API" },
];

type ModelSettings = {
  id: string;
  providerId: string;
  providerName: string;
  name: string;
  apiModel: string;
  apiProtocol: ApiProtocol;
  isDefault: boolean;
  maxRetries: number;
  maxContextTokens?: number | null;
  maxCompletionTokens?: number | null;
  maxParallelToolCalls?: number | null;
  temperature: number;
  additionalParamsSchema: Record<string, unknown>;
  defaultAdditionalParams: Record<string, unknown>;
  inputModalities: string[];
  outputModalities: string[];
  modalities: string;
};

type SaveProviderRequest = {
  id?: string;
  name: string;
  iconDataUrl?: string | null;
  baseUrl: string;
  key: string;
  apiProtocol: ApiProtocol;
  models?: SaveModelRequest[];
};

type SaveModelRequest = {
  id?: string;
  providerId: string;
  name: string;
  apiModel: string;
  apiProtocol: ApiProtocol;
  isDefault: boolean;
  maxRetries: number;
  maxContextTokens?: number | null;
  maxCompletionTokens?: number | null;
  maxParallelToolCalls?: number | null;
  temperature?: number | null;
  additionalParamsSchema: Record<string, unknown>;
  defaultAdditionalParams: Record<string, unknown>;
  inputModalities: string[];
  outputModalities: string[];
};

type McpServerSettings = {
  id: string;
  name: string;
  description: string;
  version: string;
  tags: string[];
  enabled: boolean;
  transport: string;
  command: string;
  args: string;
  cwd: string;
  envJson: string;
  url: string;
  headersJson: string;
  auth: string;
  hasAuth: boolean;
  timeoutMs: string;
  connectTimeoutMs: string;
  toolsInclude: string;
  toolsExclude: string;
  allowedAgentKinds: string[];
  commandToolsJson: string;
  homeDir: string;
  homeDirResolved: string;
  iconDataUrl: string | null;
  details: string;
};

type SaveMcpServerRequest = {
  id?: string;
  name: string;
  description: string;
  tags: string[];
  enabled: boolean;
  transport: string;
  command: string;
  args: string;
  cwd: string;
  envJson: string;
  url: string;
  headersJson: string;
  auth: string;
  hasAuth: boolean;
  timeoutMs: string;
  connectTimeoutMs: string;
  toolsInclude: string;
  toolsExclude: string;
  allowedAgentKinds: string[];
  commandToolsJson: string;
};

type TestMcpServerTool = {
  name: string;
};

type McpServerTestState = {
  status: "testing" | "success" | "error";
  toolNames: string[];
  error: string | null;
};

type NodeRuntime = {
  source: "system" | "managed";
  version: string;
  npxVersion: string;
  nodePath: string;
  npmPath: string;
  npxPath: string;
};

type NodeInstallProgressNotification = {
  requestId: number;
  stage: string;
  message: string;
  downloadedBytes?: number | null;
  totalBytes?: number | null;
};

type ProviderTemplate = {
  id: string;
  name: string;
  iconDataUrl: string | null;
  baseUrls: ProviderBaseUrlTemplate[];
  apiProtocol: ApiProtocol;
  models: ModelTemplate[];
};

type ProviderBaseUrlTemplate = {
  id: string;
  label: string;
  baseUrl: string;
};

type ModelTemplate = {
  name: string;
  apiModel: string;
  apiProtocol: ApiProtocol;
  maxRetries: number;
  maxContextTokens?: number | null;
  maxCompletionTokens?: number | null;
  maxParallelToolCalls: number;
  temperature: number;
  additionalParamsSchema: Record<string, unknown>;
  defaultAdditionalParams: Record<string, unknown>;
  inputModalities: string[];
  outputModalities: string[];
};

type MainViewState =
  | { name: "sessions" }
  | { name: "chat"; session: SessionSummary }
  | {
      name: "sessionManagement";
      session: SessionSummary;
      tab: SessionManagementTab;
      origin: SessionManagementOrigin;
    }
  | {
      name: "childTimeline";
      parent: SessionSummary;
      child: ChildSessionSummary;
      managementOrigin: SessionManagementOrigin;
    };

type ViewState = MainViewState | { name: "settings"; previous: MainViewState };

type SidecarWindowState = {
  bubblePosition?: { x: number; y: number };
};

type PersistedSidecarWindowState = {
  mode?: "main" | "bubble";
  main?: WindowBounds;
  mainMaximized?: boolean;
  bubblePosition?: WindowPoint;
};

type WindowBounds = {
  x: number;
  y: number;
  width: number;
  height: number;
};

type WindowPoint = {
  x: number;
  y: number;
};

const appWindow = getCurrentWindow();
const isBubbleWindow = appWindow.label === "bubble";
const SESSION_WINDOW_PREFIX = "session-";
const sessionWindowId = appWindow.label.startsWith(SESSION_WINDOW_PREFIX)
  ? appWindow.label.slice(SESSION_WINDOW_PREFIX.length)
  : null;
const isSessionWindow = sessionWindowId != null;
const FALLBACK_WORKSPACE_OPENERS: WorkspaceOpenersSettings = {
  defaultId: "file-manager",
  items: [
    {
      id: "file-manager",
      label: "File Explorer",
      kind: "fileManager",
      command: "",
      args: [],
      icon: "folder",
      enabled: true,
    },
  ],
};
const MAX_COMPOSER_REFERENCES = 12;
const BUBBLE_SIZE = 72;
const WINDOW_EDGE_MARGIN = 8;
const DEFAULT_MAIN_WINDOW_BOUNDS = { width: 480, height: 900 };
const AGENT_PLAN_HIDE_DELAY_MS = 500;

type ResizeDirection = Parameters<Window["startResizeDragging"]>[0];

const WINDOW_RESIZE_HANDLES: Array<{
  direction: ResizeDirection;
  className: string;
}> = [
  { direction: "North", className: "left-2 right-2 top-0 h-1.5 cursor-n-resize" },
  { direction: "South", className: "bottom-0 left-2 right-2 h-1.5 cursor-s-resize" },
  { direction: "West", className: "bottom-2 left-0 top-2 w-1.5 cursor-w-resize" },
  { direction: "East", className: "bottom-2 right-0 top-2 w-1.5 cursor-e-resize" },
  { direction: "NorthWest", className: "left-0 top-0 size-2 cursor-nw-resize" },
  { direction: "NorthEast", className: "right-0 top-0 size-2 cursor-ne-resize" },
  { direction: "SouthWest", className: "bottom-0 left-0 size-2 cursor-sw-resize" },
  { direction: "SouthEast", className: "bottom-0 right-0 size-2 cursor-se-resize" },
];

async function prepareBubbleWindow(window: Window) {
  await window.setShadow(false);
  await window.setSize(new LogicalSize(BUBBLE_SIZE, BUBBLE_SIZE));
}

const statusLabels: Record<SessionStatus, string> = {
  ready: "Ready",
  running: "Running",
  completed: "Completed",
  error: "Error",
  stopped: "Stopped",
  interrupted: "Interrupted",
  shutdown: "Shutdown",
  runtime_stopped: "Runtime stopped",
  unknown: "Unknown",
};

const statusIconClasses: Record<SessionStatus, string> = {
  ready: "text-zinc-400",
  running: "text-emerald-300",
  completed: "text-sky-300",
  error: "text-rose-300",
  stopped: "text-amber-300",
  interrupted: "text-amber-300",
  shutdown: "text-zinc-400",
  runtime_stopped: "text-zinc-400",
  unknown: "text-zinc-500",
};

const agentLiveLabels: Record<AgentLiveStatus, string> = {
  alive: "Agent alive",
  dead: "Agent not running",
};

const agentLiveIconClasses: Record<AgentLiveStatus, string> = {
  alive: "ring-1 ring-emerald-400/65 bg-emerald-400/5",
  dead: "",
};

export function SidecarApp() {
  const [theme, setTheme] = useState<AppTheme>(() => {
    if (typeof window === "undefined") {
      return DEFAULT_APP_THEME;
    }
    return readStoredAppTheme(window.localStorage);
  });
  const [view, setView] = useState<ViewState>({ name: "sessions" });
  const viewRef = useRef<ViewState>(view);
  useEffect(() => {
    viewRef.current = view;
  }, [view]);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("desktop");
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [projects, setProjects] = useState<ProjectSummary[]>([]);
  const [projectSessions, setProjectSessions] = useState<Record<string, ProjectSessionState>>({});
  useEffect(() => {
    setProjectSessions((current) => reconcileProjectSessionPages(current, sessions));
  }, [sessions]);
  const [projectCollapseOverrides, setProjectCollapseOverrides] =
    useState<ProjectCollapseOverrides>(() => {
      if (typeof window === "undefined") {
        return {};
      }
      return readProjectCollapseOverrides(window.localStorage);
    });
  const [timelineWindow, setTimelineWindowState] = useState<
    TimelineWindowState<ChatItem>
  >(() => createTimelineWindowState<ChatItem>());
  const timelineWindowRef = useRef(timelineWindow);
  const timeline = useMemo(() => selectTimelineItems(timelineWindow), [timelineWindow]);

  function commitTimelineWindow(
    update: (current: TimelineWindowState<ChatItem>) => TimelineWindowState<ChatItem>,
  ): TimelineWindowState<ChatItem> {
    const next = update(timelineWindowRef.current);
    timelineWindowRef.current = next;
    setTimelineWindowState(next);
    return next;
  }

  function beginTimelineSession(sessionId: string): TimelineRequestToken {
    const next = commitTimelineWindow((current) => beginTimelineOpen(current, sessionId));
    return timelineRequestToken(next)!;
  }

  function ownsTimelineRequest(token: TimelineRequestToken): boolean {
    const current = timelineRequestToken(timelineWindowRef.current);
    return current?.sessionId === token.sessionId && current.generation === token.generation;
  }

  function clearTimelineSession() {
    commitTimelineWindow(resetTimelineWindow);
  }

  function beginOlderTimelineRequest(): TimelineOlderRequestToken | null {
    const started = beginTimelineOlder(timelineWindowRef.current);
    if (started.state !== timelineWindowRef.current) {
      commitTimelineWindow(() => started.state);
    }
    return started.token;
  }
  const [pendingAgentInput, setPendingAgentInput] = useState<AgentInputRequest[]>([]);
  const [agentPlanState, setAgentPlanState] = useState(createAgentPlanPanelState);
  const [resolvingAgentInputId, setResolvingAgentInputId] = useState<string | null>(null);
  const [streamPreview, setStreamPreview] = useState<StreamPreview | null>(null);
  const streamPreviewRef = useRef<StreamPreview | null>(null);
  const streamPreviewGenerationRef = useRef(0);

  function commitStreamPreview(next: StreamPreview | null) {
    // Cache events can be drained before React runs effects. Keep the cursor
    // mirror current synchronously so the next request cannot reuse a page.
    streamPreviewRef.current = next;
    setStreamPreview(next);
  }

  function resetStreamPreview() {
    // Prevent an in-flight response from reviving a finalized or old turn.
    streamPreviewGenerationRef.current += 1;
    commitStreamPreview(null);
  }

  useEffect(() => {
    // [DIAG] stream preview state observed by React
    console.log("[streamPreview state]", {
      sessionId: streamPreview?.sessionId,
      textLen: streamPreview?.text.length,
      reasoningLen: streamPreview?.reasoning.length,
      cursor: streamPreview?.cursor,
    });
  }, [streamPreview]);

  useEffect(() => {
    const runId = agentPlanState.pendingHideRunId;
    if (!runId) {
      return;
    }
    const timer = window.setTimeout(() => {
      setAgentPlanState((current) => hideCompletedAgentPlan(current, runId));
    }, AGENT_PLAN_HIDE_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [agentPlanState.pendingHideRunId]);

  const [query, setQuery] = useState("");
  const [sessionPageSize, setSessionPageSize] = useState(DEFAULT_SESSION_PAGE_SIZE);
  const [sessionPageSizeLoaded, setSessionPageSizeLoaded] = useState(false);
  const [loadingProjects, setLoadingProjects] = useState(true);
  const [addProjectDraft, setAddProjectDraft] = useState<AddProjectDraft | null>(null);
  const [projectWorkspaceCandidate, setProjectWorkspaceCandidate] =
    useState<ProjectSummary | null>(null);
  const [creatingProject, setCreatingProject] = useState(false);
  const [draft, setDraft] = useState("");
  const [attachments, setAttachments] = useState<ComposerAttachment[]>([]);
  const [references, setReferences] = useState<ComposerReference[]>([]);
  const [projectContext, setProjectContext] = useState<ProjectContext | null>(null);
  const [newSessionWorkspace, setNewSessionWorkspace] = useState<string | null>(null);
  const [composerMention, setComposerMention] = useState<ComposerMentionState | null>(null);
  const [referencePicker, setReferencePicker] = useState<ReferencePickerState | null>(null);
  const [loadingSessions, setLoadingSessions] = useState(true);
  const [dedicatedSessionUnavailable, setDedicatedSessionUnavailable] = useState(false);
  const loadingTimeline = timelineWindow.initialStatus === "loading";
  const loadingOlderTimeline = timelineWindow.olderStatus === "loading";
  const hasOlderTimeline = timelineWindow.olderCursor != null;
  const [sendingInput, setSendingInput] = useState(false);
  const [interruptingInput, setInterruptingInput] = useState(false);
  const [stoppingSessionId, setStoppingSessionId] = useState<string | null>(null);
  const [resumingSessionId, setResumingSessionId] = useState<string | null>(null);
  const [autoFollowRequestKey, setAutoFollowRequestKey] = useState(0);
  const [agentRunSnapshots, setAgentRunSnapshots] = useState<AgentRunSnapshots>({});
  const [agentRunFailures, setAgentRunFailures] =
    useState<AgentRunFailureSnapshots>({});
  const [childSessionOffset, setChildSessionOffset] = useState(0);
  const [sessionViewRefreshKey, setSessionViewRefreshKey] = useState(0);
  const [contextRecoverySnapshots, setContextRecoverySnapshots] =
    useState<ContextRecoverySnapshots>({});
  const [startupProgress, setStartupProgress] = useState<StartupProgress | null>(null);
  const [visibleStartupRequestId, setVisibleStartupRequestId] = useState<number | null>(null);
  const [settings, setSettings] = useState<SettingsOverview | null>(null);
  const [loadingSettings, setLoadingSettings] = useState(false);
  const [savingSettings, setSavingSettings] = useState(false);
  const [sidecarWindowState, setSidecarWindowState] = useState<SidecarWindowState | null>(null);
  const sidecarWindowStateRef = useRef<SidecarWindowState | null>(null);
  const bubbleTransitionRef = useRef(false);
  const restoringWindowStateRef = useRef(false);
  const windowSaveTimerRef = useRef<number | null>(null);
  const attachmentsRef = useRef<ComposerAttachment[]>([]);
  const composerTextareaRef = useRef<HTMLTextAreaElement | null>(null);
  const [sessionMenu, setSessionMenu] = useState<{
    x: number;
    y: number;
    session: SessionSummary;
  } | null>(null);
  const [deleteSessionCandidate, setDeleteSessionCandidate] =
    useState<SessionSummary | null>(null);
  const [deleteWorkspace, setDeleteWorkspace] = useState(false);
  const [renameSessionCandidate, setRenameSessionCandidate] =
    useState<SessionSummary | null>(null);
  const [renameSessionTitle, setRenameSessionTitle] = useState("");
  // User bubble that asked to be reset. While non-null a confirmation
  // dialog is shown; on confirm we invoke `truncate_conversation`,
  // refresh the timeline from the returned survivors, and seed the
  // composer with the truncated prompt so the user can edit and resend.
  const [pendingTruncate, setPendingTruncate] = useState<ChatItem | null>(null);
  const [truncating, setTruncating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const activeSessionIdRef = useRef<string | null>(null);
  const agentControlsRequestRef = useRef(0);
  const eventRefreshTimerRef = useRef<number | null>(null);
  const eventRefreshInFlightRef = useRef(false);
  const sessionPageSizeRef = useRef(DEFAULT_SESSION_PAGE_SIZE);
  const sessionQueryRef = useRef("");
  const sessionPageRequestRef = useRef(0);
  const projectPageRequestRef = useRef<Record<string, number>>({});
  const pendingSessionRefreshRef = useRef(false);
  const pendingSessionSummaryRefreshRef = useRef<string | null>(null);
  const pendingChatRefreshRef = useRef<string | null>(null);
  const pendingConversationIdsRef = useRef<Set<number>>(new Set());
  const pendingStreamPreviewRefreshRef = useRef<string | null>(null);
  const submittingInputRef = useRef(false);
  const startupRequestSequenceRef = useRef(0);
  const composingRef = useRef(false);
  const composerBusyRef = useRef(false);
  const dedicatedSessionLoadRef = useRef(0);

  useLayoutEffect(() => {
    resizeComposerTextarea(composerTextareaRef.current);
  }, [draft, view.name]);

  useEffect(() => {
    function resizeComposerOnWindowChange() {
      resizeComposerTextarea(composerTextareaRef.current);
    }
    window.addEventListener("resize", resizeComposerOnWindowChange);
    return () => window.removeEventListener("resize", resizeComposerOnWindowChange);
  }, []);

  useEffect(() => {
    if (isBubbleWindow) {
      void prepareBubbleWindow(appWindow);
      const cleanup = setupSidecarWindowStatePersistence();
      return () => {
        cleanup.then((dispose) => dispose()).catch(() => {});
      };
    }
    if (isSessionWindow) {
      void refreshSettingsOverview(false);
      return;
    }
    void restoreSidecarWindowState();
    const cleanup = setupSidecarWindowStatePersistence();
    void restoreSessionPageSize();
    void refreshSettingsOverview(false);
    return () => {
      cleanup.then((dispose) => dispose()).catch(() => {});
    };
  }, []);

  useEffect(() => {
    if (isBubbleWindow || isSessionWindow || !sessionPageSizeLoaded) {
      return;
    }
    sessionPageSizeRef.current = sessionPageSize;
    sessionQueryRef.current = query;
    // Invalidate an older in-flight page immediately. The replacement query
    // may be debounced, but stale results should never flash after the user
    // has already changed the search text or page.
    sessionPageRequestRef.current += 1;
    const timer = window.setTimeout(
      () => void refreshSessions(),
      query.trim() ? 250 : 0,
    );
    return () => window.clearTimeout(timer);
  }, [query, sessionPageSize, sessionPageSizeLoaded]);

  useEffect(() => {
    if (!settings || !sessionPageSizeLoaded) {
      return;
    }
    if (sessionPageSizeRef.current === settings.sessionPageSize) {
      return;
    }
    sessionPageSizeRef.current = settings.sessionPageSize;
    setSessionPageSize(settings.sessionPageSize);
  }, [settings?.sessionPageSize, sessionPageSizeLoaded]);

  useEffect(() => {
    if (isBubbleWindow) {
      return;
    }
    let disposed = false;
    const unlistenDataChanged = listen<DataChangedNotification>(DATA_CHANGED_EVENT, (event) => {
      if (disposed) {
        return;
      }
      const changed = event.payload;
      if (sessionWindowId && changed.sessionId !== sessionWindowId) {
        return;
      }
      scheduleDataChangedRefresh(changed);
      if (
        (changed.entityKind === "agent_input" || changed.entityKind === "agent_plan") &&
        changed.sessionId &&
        viewRef.current.name === "chat" &&
        viewRef.current.session.id === changed.sessionId
      ) {
        void refreshAgentControls(changed.sessionId);
      }
      const viewSnapshot = viewRef.current;
      const refreshChildView =
        (viewSnapshot.name === "childTimeline" &&
          changed.sessionId === viewSnapshot.child.id &&
          changed.entityKind !== "streamChunk" &&
          changed.entityKind !== "stream_chunk") ||
        (viewSnapshot.name === "sessionManagement" &&
          changed.entityKind !== "streamChunk" &&
          changed.entityKind !== "stream_chunk");
      if (refreshChildView) {
        setSessionViewRefreshKey((current) => current + 1);
      }
    });
    const unlistenAgentRunError = listen<AgentRunErrorNotification>(
      AGENT_RUN_ERROR_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        const notification = event.payload;
        if (sessionWindowId && notification.sessionId !== sessionWindowId) {
          return;
        }
        scheduleDataChangedRefresh({
          sessionId: notification.sessionId,
          entityKind: "session",
          entityId: notification.sessionId,
        });
        if (notification.error.type === "streamCancel") {
          return;
        }
        setAgentRunFailures((current) => ({
          ...current,
          [notification.sessionId]: notification.error,
        }));
        setError(agentRunErrorMessage(notification.error));
      },
    );
    const unlistenAgentCompletionError = listen<AgentCompletionErrorNotification>(
      AGENT_COMPLETION_ERROR_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        const notification = event.payload;
        if (sessionWindowId && notification.sessionId !== sessionWindowId) {
          return;
        }
        setError(
          `Model request failed. Retrying (${notification.retryCount}): ${notification.error.message}`,
        );
      },
    );
    const unlistenAgentRunState = listen<AgentRunStateNotification>(
      AGENT_RUN_STATE_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        const notification = event.payload;
        if (sessionWindowId && notification.sessionId !== sessionWindowId) {
          return;
        }
        setAgentRunSnapshots((current) =>
          applyAgentRunState(current, notification),
        );
        const currentView = viewRef.current;
        if (
          currentView.name === "chat" &&
          currentView.session.id === notification.sessionId
        ) {
          setAgentPlanState((current) =>
            applyAgentPlanRunState(current, notification.runId, notification.state),
          );
        }
        if (notification.state === "running") {
          setAgentRunFailures((current) => {
            if (!(notification.sessionId in current)) {
              return current;
            }
            const next = { ...current };
            delete next[notification.sessionId];
            return next;
          });
          setStartupProgress((current) =>
            finishStartupForRun(current, notification.sessionId),
          );
        }
        if (notification.state !== "running") {
          setContextRecoverySnapshots((current) =>
            clearContextRecovery(current, notification.sessionId),
          );
          scheduleDataChangedRefresh({
            sessionId: notification.sessionId,
            entityKind: "session",
            entityId: notification.sessionId,
          });
        }
      },
    );
    const unlistenMcpState = listen<McpStateNotification>(
      MCP_STATE_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        if (sessionWindowId && event.payload.sessionId !== sessionWindowId) {
          return;
        }
        setStartupProgress((current) =>
          applyMcpState(current, event.payload),
        );
      },
    );
    const unlistenSessionStart = listen<SessionStartNotification>(
      SESSION_START_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        const notification = event.payload;
        if (notification.sessionId) {
          const viewSnapshot = viewRef.current;
          if (
            viewSnapshot.name !== "chat" ||
            viewSnapshot.session.id !== notification.sessionId
          ) {
            return;
          }
        } else if (!submittingInputRef.current) {
          // A newly-created session has no id until Core finishes creating
          // it. Only attach this global notification to the local submit
          // operation that initiated the creation.
          return;
        }
        startupRequestSequenceRef.current += 1;
        const requestId = startupRequestSequenceRef.current;
        setStartupProgress((current) =>
          applySessionStart(current, requestId, notification),
        );
      },
    );
    const unlistenContextRecovery = listen<ContextRecoveryNotification>(
      CONTEXT_RECOVERY_EVENT,
      (event) => {
        if (disposed) {
          return;
        }
        if (sessionWindowId && event.payload.sessionId !== sessionWindowId) {
          return;
        }
        setContextRecoverySnapshots((current) =>
          applyContextRecoveryState(current, event.payload),
        );
      },
    );
    return () => {
      disposed = true;
      if (eventRefreshTimerRef.current != null) {
        window.clearTimeout(eventRefreshTimerRef.current);
        eventRefreshTimerRef.current = null;
      }
      unlistenDataChanged.then((dispose) => dispose()).catch(() => {});
      unlistenAgentRunError.then((dispose) => dispose()).catch(() => {});
      unlistenAgentCompletionError.then((dispose) => dispose()).catch(() => {});
      unlistenAgentRunState.then((dispose) => dispose()).catch(() => {});
      unlistenMcpState.then((dispose) => dispose()).catch(() => {});
      unlistenSessionStart.then((dispose) => dispose()).catch(() => {});
      unlistenContextRecovery.then((dispose) => dispose()).catch(() => {});
    };
  }, []);

  useEffect(() => {
    if (!sessionWindowId) {
      return;
    }
    dedicatedSessionLoadRef.current += 1;
    const requestId = dedicatedSessionLoadRef.current;
    void invoke<SessionSummary>("load_session_summary", {
      sessionId: sessionWindowId,
    })
      .then((session) => {
        if (dedicatedSessionLoadRef.current === requestId) {
          setDedicatedSessionUnavailable(false);
          return openSession(session);
        }
      })
      .catch((caught) => {
        if (dedicatedSessionLoadRef.current === requestId) {
          setDedicatedSessionUnavailable(true);
          setError(errorMessage(caught));
          setLoadingSessions(false);
        }
      });
    return () => {
      if (dedicatedSessionLoadRef.current === requestId) {
        dedicatedSessionLoadRef.current += 1;
      }
    };
  }, []);

  useEffect(() => {
    attachmentsRef.current = attachments;
  }, [attachments]);

  useEffect(() => {
    if (!startupProgress) {
      setVisibleStartupRequestId(null);
      return;
    }
    const requestId = startupProgress.requestId;
    const timeout = window.setTimeout(() => {
      setVisibleStartupRequestId(requestId);
    }, 250);
    return () => window.clearTimeout(timeout);
  }, [startupProgress?.requestId]);

  useEffect(() => {
    return () => {
      for (const attachment of attachmentsRef.current) {
        revokeAttachmentPreview(attachment);
      }
    };
  }, []);

  useEffect(() => {
    window.localStorage.setItem(THEME_STORAGE_KEY, theme);
  }, [theme]);

  useEffect(() => {
    window.localStorage.setItem(
      PROJECT_COLLAPSE_STORAGE_KEY,
      JSON.stringify(projectCollapseOverrides),
    );
  }, [projectCollapseOverrides]);

  useEffect(() => {
    if (!error) {
      return;
    }
    const timeout = window.setTimeout(() => setError(null), 15_000);
    return () => window.clearTimeout(timeout);
  }, [error]);

  useEffect(() => {
    if (!sessionMenu) {
      return;
    }
    function closeMenu() {
      setSessionMenu(null);
    }
    window.addEventListener("mousedown", closeMenu);
    window.addEventListener("keydown", closeMenu);
    return () => {
      window.removeEventListener("mousedown", closeMenu);
      window.removeEventListener("keydown", closeMenu);
    };
  }, [sessionMenu]);

  const activeSessionId = view.name === "chat" ? view.session.id : null;
  const composerMentionOptions = useMemo(
    () => buildComposerMentionOptions(composerMention?.query ?? "", activeSessionId == null),
    [activeSessionId, composerMention?.query],
  );
  // Mirror `view` into a ref so IPC event handlers — which fire
  // synchronously on every service notification and read on the same
  // tick the event arrives on — always see the *current* chat view, not
  // the stale one captured when the listener was registered. Without
  // this mirror, `useEffect [activeSessionId]` only commits the new
  // session id *after* the React render, by which time the stream-chunk
  // notifications for the freshly created session have already arrived
  // and been dropped because `activeSessionIdRef.current` was still null.
  useEffect(() => {
    activeSessionIdRef.current = activeSessionId;
  }, [activeSessionId]);

  const activeSessionRunning = activeSessionId
    ? agentRunSnapshots[activeSessionId]?.state === "running"
    : false;
  const composerBusy = sendingInput || activeSessionRunning || startupProgress != null;
  const composerBlockedByInput = pendingAgentInput.length > 0;
  const latestUsage = view.name === "chat"
    ? usageFromValue(view.session.latestUsage)
    : null;
  useEffect(() => {
    composerBusyRef.current = composerBusy;
  }, [composerBusy]);

  function beginStartupProgress(sessionId: string | null): number {
    startupRequestSequenceRef.current += 1;
    const requestId = startupRequestSequenceRef.current;
    setVisibleStartupRequestId(null);
    setStartupProgress(createStartupProgress(requestId, sessionId));
    return requestId;
  }

  function bindStartupProgressSession(requestId: number, sessionId: string) {
    setStartupProgress((current) =>
      bindStartupSession(current, requestId, sessionId),
    );
  }

  function endStartupProgress(requestId: number) {
    setStartupProgress((current) =>
      finishStartupRequest(current, requestId),
    );
  }

  async function restoreSidecarWindowState() {
    restoringWindowStateRef.current = true;
    try {
      const state = await invoke<PersistedSidecarWindowState>("load_sidecar_window_state");
      if (state.main) {
        await appWindow.setSize(
          new PhysicalSize(
            Math.max(360, state.main.width || DEFAULT_MAIN_WINDOW_BOUNDS.width),
            Math.max(620, state.main.height || DEFAULT_MAIN_WINDOW_BOUNDS.height),
          ),
        );
        await appWindow.setPosition(new PhysicalPosition(state.main.x, state.main.y));
      }
      if (state.mainMaximized) {
        await appWindow.maximize();
      }
      if (state.mode === "bubble") {
        const bubbleWindow = await Window.getByLabel("bubble");
        if (bubbleWindow) {
          const bubblePosition = state.bubblePosition ?? await fallbackBubblePosition();
          await prepareBubbleWindow(bubbleWindow);
          await bubbleWindow.setPosition(
            new PhysicalPosition(bubblePosition.x, bubblePosition.y),
          );
          await bubbleWindow.show();
          await bubbleWindow.setFocus();
          await appWindow.hide();
        }
      }
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      window.setTimeout(() => {
        restoringWindowStateRef.current = false;
      }, 300);
    }
  }

  async function setupSidecarWindowStatePersistence() {
    const unlistenMoved = await appWindow.onMoved(() => {
      scheduleSidecarWindowStateSave(isBubbleWindow ? "bubble" : "main");
    });
    const unlistenResized = isBubbleWindow
      ? null
      : await appWindow.onResized(() => {
          scheduleSidecarWindowStateSave("main");
        });

    return () => {
      unlistenMoved();
      unlistenResized?.();
      if (windowSaveTimerRef.current != null) {
        window.clearTimeout(windowSaveTimerRef.current);
        windowSaveTimerRef.current = null;
      }
    };
  }

  function scheduleSidecarWindowStateSave(mode: "main" | "bubble") {
    if (restoringWindowStateRef.current || bubbleTransitionRef.current) {
      return;
    }
    if (windowSaveTimerRef.current != null) {
      window.clearTimeout(windowSaveTimerRef.current);
    }
    windowSaveTimerRef.current = window.setTimeout(() => {
      windowSaveTimerRef.current = null;
      void saveSidecarWindowState(mode);
    }, 350);
  }

  async function saveSidecarWindowState(mode: "main" | "bubble") {
    try {
      const state: PersistedSidecarWindowState = { mode };
      if (mode === "main") {
        const mainWindow = isBubbleWindow ? await Window.getByLabel("main") : appWindow;
        if (!mainWindow) {
          return;
        }
        const maximized = await mainWindow.isMaximized();
        state.mainMaximized = maximized;
        if (!maximized) {
          state.main = await captureWindowBounds(mainWindow);
        }
      } else {
        const bubbleWindow = isBubbleWindow ? appWindow : await Window.getByLabel("bubble");
        if (bubbleWindow) {
          state.bubblePosition = await captureWindowPosition(bubbleWindow);
        }
      }
      await invoke("save_sidecar_window_state", { request: { state } });
      if (state.bubblePosition) {
        const next = {
          ...sidecarWindowStateRef.current,
          bubblePosition: state.bubblePosition,
        };
        sidecarWindowStateRef.current = next;
        setSidecarWindowState(next);
      }
    } catch (caught) {
      console.warn("failed to save sidecar window state", caught);
    }
  }

  async function refreshAgentControls(sessionId: string) {
    agentControlsRequestRef.current += 1;
    const requestId = agentControlsRequestRef.current;
    try {
      const [requests, plan] = await Promise.all([
        invoke<AgentInputRequest[]>("list_pending_agent_input", {
          request: { sessionId },
        }),
        invoke<AgentPlan | null>("get_agent_plan", {
          request: { sessionId },
        }),
      ]);
      const current = viewRef.current;
      if (
        requestId !== agentControlsRequestRef.current ||
        current.name !== "chat" ||
        current.session.id !== sessionId
      ) {
        return;
      }
      setPendingAgentInput(requests);
      setAgentPlanState((current) => applyAgentPlanRefresh(current, plan));
    } catch (caught) {
      console.warn("failed to refresh agent controls", caught);
    }
  }

  useEffect(() => {
    if (!activeSessionId) {
      agentControlsRequestRef.current += 1;
      setPendingAgentInput([]);
      setAgentPlanState(createAgentPlanPanelState());
      return;
    }
    setAgentPlanState(createAgentPlanPanelState());
    void refreshAgentControls(activeSessionId);
    const interval = window.setInterval(() => {
      void refreshAgentControls(activeSessionId);
    }, 1_000);
    return () => window.clearInterval(interval);
  }, [activeSessionId]);

  async function answerAgentInput(requestId: string, answer: Record<string, string>) {
    if (!activeSessionId) {
      return;
    }
    setResolvingAgentInputId(requestId);
    setError(null);
    try {
      await invoke("answer_agent_input", {
        request: { sessionId: activeSessionId, requestId, answer },
      });
      await refreshAgentControls(activeSessionId);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setResolvingAgentInputId((current) => current === requestId ? null : current);
    }
  }

  async function cancelAgentInput(requestId: string) {
    if (!activeSessionId) {
      return;
    }
    setResolvingAgentInputId(requestId);
    setError(null);
    try {
      await invoke("cancel_agent_input", {
        request: { sessionId: activeSessionId, requestId },
      });
      await refreshAgentControls(activeSessionId);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setResolvingAgentInputId((current) => current === requestId ? null : current);
    }
  }

  // Fallback poller: kicks in only while the assistant is actively running
  // so we can re-prime the timeline even if the `data-changed` IPC channel
  // drops a chunk. It self-stops when the composer goes idle; once the
  // assistant has finished the DB is the source of truth and the final
  // timeline is already rendered, so no polling is needed.
  useEffect(() => {
    if (!activeSessionId || !composerBusy) {
      return;
    }
    void refreshChatSession(activeSessionId, true);
    const interval = window.setInterval(() => {
      void refreshChatSession(activeSessionId, true);
    }, 1500);
    return () => window.clearInterval(interval);
  }, [activeSessionId, composerBusy]);

  function scheduleDataChangedRefresh(changed: DataChangedNotification) {
    // Read the active session id from the `viewRef` mirror (synchronously
    // updated by a `useEffect [view]`), not from `activeSessionIdRef`,
    // because service notifications can arrive on the same tick the
    // `setView({ name: "chat", ... })` commit landed — i.e. before
    // `useEffect [activeSessionId]` has had a chance to fire — and we
    // would otherwise treat every stream-chunk notification as
    // belonging to "no session" and drop it.
    const viewSnapshot = viewRef.current;
    const activeId =
      viewSnapshot.name === "chat" ? viewSnapshot.session.id : null;
    // Stream/timeline events always target the *currently active* session:
    // if the renderer is sitting on a chat view, the only session we care
    // about is the one the user is reading. Earlier this also required
    // `changed.sessionId === activeId`, but the actor occasionally emits
    // stream-chunk/timeline notifications whose `sessionId` field disagrees
    // with the freshly created session id we already accepted via
    // `send_user_input` (the Webview ends up effectively muted for that
    // turn). Trusting `activeId` here keeps the UI live; the refresh
    // helpers themselves re-check `activeSessionIdRef.current` before
    // touching state, so stale active ids still no-op.
    const ownsSession = activeId != null;
    if (
      ownsSession &&
      (changed.entityKind === "streamChunk" || changed.entityKind === "stream_chunk")
    ) {
      pendingStreamPreviewRefreshRef.current = activeId;
    }
    if (
      ownsSession &&
      ["session", "timeline", "chatItem", "toolCall"].includes(changed.entityKind)
    ) {
      pendingChatRefreshRef.current = activeId;
      if (changed.entityKind === "timeline" && changed.entityId) {
        const conversationId = Number(changed.entityId);
        if (Number.isSafeInteger(conversationId)) {
          pendingConversationIdsRef.current.add(conversationId);
        }
      }
    }
    if (ownsSession && changed.entityKind === "session") {
      pendingSessionSummaryRefreshRef.current = activeId;
    }
    if (["sessionList", "session", "model", "settings"].includes(changed.entityKind)) {
      pendingSessionRefreshRef.current = true;
    }
    // No throttling: every chunk event triggers a fresh
    // `load_session_stream_preview` IPC so the renderer can read
    // whatever's currently sitting in the Rust stream cache and apply
    // it incrementally. Earlier this was throttled to 100ms with an
    // in-flight gate, which (combined with the cache.clear() that
    // runs the moment `collect_rig_stream` finishes) caused the
    // stream preview to land in one big slam instead of incrementally.
    void flushDataChangedRefresh();
  }

  async function flushDataChangedRefresh() {
    if (eventRefreshInFlightRef.current) {
      // An IPC is already in flight — let it finish; the `finally`
      // block below will re-invoke ourselves if there's still pending
      // work to drain.
      return;
    }
    const chatSessionId = pendingChatRefreshRef.current;
    const sessionSummaryId = pendingSessionSummaryRefreshRef.current;
    const streamPreviewSessionId = pendingStreamPreviewRefreshRef.current;
    const conversationIds = new Set(pendingConversationIdsRef.current);
    const refreshSessionsOnly = pendingSessionRefreshRef.current;
    pendingChatRefreshRef.current = null;
    pendingSessionSummaryRefreshRef.current = null;
    pendingStreamPreviewRefreshRef.current = null;
    pendingConversationIdsRef.current.clear();
    pendingSessionRefreshRef.current = false;
    if (!chatSessionId && !sessionSummaryId && !streamPreviewSessionId && !refreshSessionsOnly) {
      return;
    }
    eventRefreshInFlightRef.current = true;
    try {
      // If the final stream chunk and its persisted conversation arrive in
      // the same batch, consume the chunk first. The authoritative DB refresh
      // then wins deterministically and a late cache pull cannot resurrect
      // the virtual timeline item it just replaced.
      if (streamPreviewSessionId) {
        await refreshStreamPreview(streamPreviewSessionId, true);
      }
      const tasks: Promise<unknown>[] = [];
      if (chatSessionId) {
        tasks.push(refreshChatSession(chatSessionId, true, conversationIds));
      }
      if (sessionSummaryId) {
        tasks.push(refreshActiveSessionSummary(sessionSummaryId, true));
      }
      if (refreshSessionsOnly) {
        tasks.push(refreshSessions());
      }
      if (tasks.length === 0) {
        return;
      }
      await Promise.all(tasks);
    } finally {
      eventRefreshInFlightRef.current = false;
      // Drain any pending events that landed while we were awaiting.
      if (
        pendingChatRefreshRef.current ||
        pendingSessionSummaryRefreshRef.current ||
        pendingStreamPreviewRefreshRef.current ||
        pendingSessionRefreshRef.current
      ) {
        void flushDataChangedRefresh();
      }
    }
  }

  async function refreshSessions(): Promise<void> {
    const requestId = ++sessionPageRequestRef.current;
    setLoadingSessions(true);
    setLoadingProjects(true);
    setError(null);
    const normalizedQuery = sessionQueryRef.current.trim();
    try {
      const [recentPage, projectRows] = await Promise.all([
        invoke<SessionPage>("list_sessions", {
          request: {
            offset: 0,
            limit: RECENT_SESSION_LIMIT,
            query: normalizedQuery || null,
          },
        }),
        invoke<ProjectSummary[]>("list_projects"),
      ]);
      if (requestId !== sessionPageRequestRef.current) {
        return;
      }
      const orderedProjects = sortHomeProjects(projectRows);
      setSessions(recentPage.items);
      setProjects(orderedProjects);
      setLoadingProjects(false);

      const expandedProjects = orderedProjects.filter(
        (project) => !projectIsCollapsed(project, projectCollapseOverrides),
      );
      setProjectSessions((current) => {
        const next = { ...current };
        for (const project of expandedProjects) {
          const previous = current[project.id];
          next[project.id] = {
            items: previous?.query === normalizedQuery ? previous.items : [],
            hasMore: previous?.hasMore ?? false,
            loading: true,
            loaded: previous?.loaded ?? false,
            query: normalizedQuery,
          };
        }
        return next;
      });
      const pages = await Promise.all(
        expandedProjects.map(async (project) => {
          const previous = projectSessions[project.id];
          const limit = Math.max(
            sessionPageSizeRef.current,
            previous?.query === normalizedQuery ? previous.items.length : 0,
          );
          try {
            const page = await invoke<SessionPage>("list_sessions", {
              request: {
                offset: 0,
                limit,
                query: normalizedQuery || null,
                projectId: project.id,
              },
            });
            return { projectId: project.id, page };
          } catch (caught) {
            return { projectId: project.id, error: errorMessage(caught) };
          }
        }),
      );
      if (requestId !== sessionPageRequestRef.current) {
        return;
      }
      setProjectSessions((current) => {
        const next = { ...current };
        for (const result of pages) {
          next[result.projectId] = result.page
            ? {
                items: result.page.items,
                hasMore: result.page.hasMore,
                loading: false,
                loaded: true,
                query: normalizedQuery,
              }
            : {
                items: [],
                hasMore: false,
                loading: false,
                loaded: true,
                query: normalizedQuery,
                error: result.error,
              };
        }
        return next;
      });
    } catch (caught) {
      if (requestId === sessionPageRequestRef.current) {
        setError(errorMessage(caught));
      }
    } finally {
      if (requestId === sessionPageRequestRef.current) {
        setLoadingSessions(false);
        setLoadingProjects(false);
      }
    }
  }

  async function loadMoreProjectSessions(projectId: string, reset = false) {
    const current = projectSessions[projectId];
    const normalizedQuery = sessionQueryRef.current.trim();
    if (current?.loading || (!reset && current?.loaded && !current.hasMore)) {
      return;
    }
    const offset = reset || current?.query !== normalizedQuery ? 0 : current?.items.length ?? 0;
    const requestId = (projectPageRequestRef.current[projectId] ?? 0) + 1;
    projectPageRequestRef.current[projectId] = requestId;
    setProjectSessions((pages) => ({
      ...pages,
      [projectId]: {
        items: offset === 0 ? [] : pages[projectId]?.items ?? [],
        hasMore: pages[projectId]?.hasMore ?? false,
        loading: true,
        loaded: pages[projectId]?.loaded ?? false,
        query: normalizedQuery,
      },
    }));
    try {
      const page = await invoke<SessionPage>("list_sessions", {
        request: {
          offset,
          limit: sessionPageSizeRef.current,
          query: normalizedQuery || null,
          projectId,
        },
      });
      if (projectPageRequestRef.current[projectId] !== requestId) {
        return;
      }
      setProjectSessions((pages) => ({
        ...pages,
        [projectId]: {
          items: offset === 0
            ? page.items
            : appendUniqueById(pages[projectId]?.items ?? [], page.items),
          hasMore: page.hasMore,
          loading: false,
          loaded: true,
          query: normalizedQuery,
        },
      }));
    } catch (caught) {
      if (projectPageRequestRef.current[projectId] !== requestId) {
        return;
      }
      setProjectSessions((pages) => ({
        ...pages,
        [projectId]: {
          items: pages[projectId]?.items ?? [],
          hasMore: false,
          loading: false,
          loaded: true,
          query: normalizedQuery,
          error: errorMessage(caught),
        },
      }));
    }
  }

  function toggleProjectGroup(project: ProjectSummary) {
    const collapsed = projectIsCollapsed(project, projectCollapseOverrides);
    setProjectCollapseOverrides((current) => ({ ...current, [project.id]: !collapsed }));
    const page = projectSessions[project.id];
    if (collapsed && (!page?.loaded || page.query !== sessionQueryRef.current.trim())) {
      void loadMoreProjectSessions(project.id, true);
    }
  }

  function confirmHomeProjectWorkspace(project: ProjectSummary, workspace: string) {
    const normalizedWorkspace = workspace.trim();
    setProjectContext(projectContextWithWorkspace(project, normalizedWorkspace));
    setNewSessionWorkspace(normalizedWorkspace || null);
    setProjectWorkspaceCandidate(null);
    window.requestAnimationFrame(() => composerTextareaRef.current?.focus());
  }

  function addSessionReference(session: Pick<SessionSummary, "id" | "title">) {
    addComposerReferences([
      {
        id: createAttachmentId(),
        kind: "session",
        label: session.title || session.id,
        sessionId: session.id,
      },
    ]);
  }

  function addHomeSessionContext(
    project: ProjectSummary,
    session: Pick<SessionSummary, "id" | "title" | "workspace">,
  ) {
    setProjectContext(projectContextFromSession(project, session));
    setNewSessionWorkspace(session.workspace.trim() || null);
    addSessionReference(session);
    window.requestAnimationFrame(() => composerTextareaRef.current?.focus());
  }

  function beginAddProject() {
    setAddProjectDraft({ name: "", path: "" });
  }

  async function saveNewProject(draft: AddProjectDraft) {
    setCreatingProject(true);
    setError(null);
    try {
      await invoke<ProjectSummary>("create_project", {
        request: { name: draft.name.trim(), rootPath: draft.path.trim() },
      });
      setAddProjectDraft(null);
      await refreshSessions();
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setCreatingProject(false);
    }
  }

  async function restoreSessionPageSize() {
    try {
      const pageSize = await invoke<number>("load_session_page_size");
      sessionPageSizeRef.current = pageSize;
      setSessionPageSize(pageSize);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSessionPageSizeLoaded(true);
    }
  }

  async function refreshStreamPreview(sessionId: string, silent: boolean) {
    try {
      const t0 = performance.now();
      const requestGeneration = streamPreviewGenerationRef.current;
      // Pull the next delta after whatever cursor we last observed.
      // `streamPreview` is null when there's never been one for this
      // session, in which case the backend returns the full snapshot
      // (cursor = None → cache.get_data(None)).
      const existingCursor = streamPreviewRef.current?.sessionId === sessionId
        ? streamPreviewRef.current?.cursor ?? null
        : null;
      const delta = await invoke<StreamPreview>("load_session_stream_preview", {
        sessionId,
        cursor: existingCursor,
      });
      const elapsed = Math.round(performance.now() - t0);
      // [DIAG] raw cache pull result — the most useful log when
      // diagnosing "stream preview never updates". Tells us exactly
      // what came back from the backend cache and which cursor we
      // asked for.
      console.log("[stream cache pull]", {
        elapsedMs: elapsed,
        sessionId,
        askedCursor: existingCursor,
        gotCursor: delta.cursor,
        textLen: delta.text.length,
        reasoningLen: delta.reasoning.length,
        textHead: delta.text.slice(0, 24),
      });
      const viewSnapshot = viewRef.current;
      const currentActive =
        viewSnapshot.name === "chat"
          ? viewSnapshot.session.id
          : activeSessionIdRef.current;
      if (
        currentActive !== sessionId ||
        delta.sessionId !== sessionId ||
        requestGeneration !== streamPreviewGenerationRef.current
      ) {
        return;
      }

      const merged = mergeStreamPreviewDelta(
        streamPreviewRef.current,
        delta,
        existingCursor,
      );
      if (!merged.applied) {
        console.log("[stream cache pull] ignored stale cursor", {
          sessionId,
          askedCursor: existingCursor,
          currentCursor: streamPreviewRef.current?.cursor ?? null,
          gotCursor: delta.cursor,
        });
        // The stale response may also contain chunks newer than the page that
        // won the race. Re-read from the current cursor instead of trying to
        // infer the overlap from text. The event drain's finally block will
        // pick this up after the current request releases its in-flight gate.
        pendingStreamPreviewRefreshRef.current = sessionId;
        return;
      }
      commitStreamPreview(merged.preview);
    } catch (caught) {
      console.error("[stream cache pull] FAILED", caught);
      if (!silent) {
        setError(errorMessage(caught));
      }
    }
  }

  async function refreshChatSession(
    sessionId: string,
    silent: boolean,
    changedConversationIds: ReadonlySet<number> = new Set(),
  ) {
    if (!silent) {
      setError(null);
    }
    let token = timelineRequestToken(timelineWindowRef.current);
    if (!token || token.sessionId !== sessionId) {
      token = beginTimelineSession(sessionId);
    }
    const requestToken = token;
    const canLoadTargetedEntries =
      changedConversationIds.size > 0 &&
      timelineWindowRef.current.initialStatus === "ready";
    const t0 = performance.now();
    try {
      if (canLoadTargetedEntries) {
        const entries = await invoke<ChatTimelineEntry[]>("load_session_timeline_entries", {
          request: {
            sessionId,
            conversationIds: [...changedConversationIds],
          },
        });
        const hydratedEntries: TimelineWindowEntry<ChatItem>[] = await Promise.all(
          entries.map(async (entry) => ({
            conversationId: entry.conversationId,
            items: await hydrateToolIcons(entry.items),
          })),
        );
        commitTimelineWindow((current) =>
          reconcileTimelineEntries(current, requestToken, hydratedEntries),
        );
        const timelineRows = hydratedEntries.flatMap((entry) => entry.items);
        const timelineHasChangedAssistant = timelineRows.some(
          (row) => row.role === "assistant" && changedConversationIds.has(row.id),
        );
        if (
          timelineHasChangedAssistant &&
          streamPreviewRef.current?.sessionId === sessionId &&
          ownsTimelineRequest(requestToken)
        ) {
          resetStreamPreview();
        }
        return;
      }

      const timelinePage = await invoke<ChatTimelinePage>("load_session_timeline", {
        sessionId,
      });
      const timelineRows = await hydrateToolIcons(timelinePage.items);
      const elapsed = Math.round(performance.now() - t0);
      // [DIAG] refresh result
      console.log("[refreshChat]", {
        sessionId,
        timelineRows: timelineRows.length,
        roles: timelineRows.map((row) => row.role).join(","),
        elapsedMs: elapsed,
        activeIdNow: activeSessionIdRef.current,
      });
      commitTimelineWindow((current) =>
        reconcileTimelineTail(
          current,
          requestToken,
          timelineRows,
          timelinePage.olderCursor,
        ),
      );
      // A conversation notification is emitted only after its DB write has
      // committed. Replace the virtual stream row only when that exact
      // conversation is present as an assistant row; historical assistant
      // messages must not terminate the current stream.
      const timelineHasChangedAssistant = timelineRows.some(
        (row) => row.role === "assistant" && changedConversationIds.has(row.id),
      );
      if (
        timelineHasChangedAssistant &&
        streamPreviewRef.current?.sessionId === sessionId &&
        ownsTimelineRequest(requestToken)
      ) {
        console.log("[refreshChat] replacing virtual stream item from DB", {
          conversationIds: [...changedConversationIds],
        });
        resetStreamPreview();
      }
    } catch (caught) {
      if (ownsTimelineRequest(requestToken) && timelineWindowRef.current.initialStatus === "loading") {
        commitTimelineWindow((current) =>
          failTimelineOpen(current, requestToken, errorMessage(caught)),
        );
      }
      if (!silent && ownsTimelineRequest(requestToken)) {
        setError(errorMessage(caught));
      }
    }
  }

  async function refreshActiveSessionSummary(sessionId: string, silent: boolean) {
    try {
      const session = await invoke<SessionSummary>("load_session_summary", { sessionId });
      setView((current) =>
        current.name === "chat" && current.session.id === sessionId
          ? { name: "chat", session }
          : current,
      );
    } catch (caught) {
      if (!silent) {
        setError(errorMessage(caught));
      }
    }
  }

  async function openSession(session: SessionSummary) {
    if (!isSessionWindow) {
      try {
        const focused = await invoke<boolean>("focus_session_window", {
          sessionId: session.id,
        });
        if (focused) {
          return;
        }
      } catch (caught) {
        console.warn("Failed to check for a dedicated session window", caught);
      }
    }
    setView({ name: "chat", session });
    const timelineToken = beginTimelineSession(session.id);
    resetStreamPreview();
    setError(null);
    const hasDraft =
      draft.trim().length > 0 || attachments.length > 0 || references.length > 0;
    if (hasDraft) {
      // Forward the composer contents to the Rust service: it spawns the
      // agent if it was dead (e.g. after a restart) and otherwise just
      // pushes the message into the live agent's mailbox — same path for
      // both cases now that `send_user_input` is unified.
      const startupRequestId = beginStartupProgress(session.id);
      setSendingInput(true);
      try {
        const serializedAttachments = await serializeAttachments(attachments);
        clearToolIconCache(session.id);
        const response = await invoke<SendUserInputResponse>("send_user_input", {
          request: {
            sessionId: session.id,
            text: draft,
            attachments: serializedAttachments,
            references: serializeReferences(references),
          },
        });
        bindStartupProgressSession(startupRequestId, response.session.id);
        // The run event may have arrived before the new session id was known,
        // or may have been missed while the renderer listener was attaching.
        // A successful response means session preparation and input enqueueing
        // both completed, so it is also a terminal signal for this overlay.
        endStartupProgress(startupRequestId);
        setSessions(response.sessions.slice(0, RECENT_SESSION_LIMIT));
        const timelineRows = await hydrateToolIcons(response.timeline);
        if (!ownsTimelineRequest(timelineToken)) {
          return;
        }
        commitTimelineWindow((current) =>
          completeTimelineOpen(
            current,
            timelineToken,
            timelineRows,
            response.timelineOlderCursor,
          ),
        );
        resetStreamPreview();
        setView({ name: "chat", session: response.session });
        setDraft("");
        clearAttachments();
        clearComposerReferences();
        setProjectContext(null);
        setNewSessionWorkspace(null);
      } catch (caught) {
        endStartupProgress(startupRequestId);
        commitTimelineWindow((current) =>
          failTimelineOpen(current, timelineToken, errorMessage(caught)),
        );
        if (ownsTimelineRequest(timelineToken)) {
          setError(errorMessage(caught));
        }
      } finally {
        setSendingInput(false);
      }
      return;
    }
    try {
      const previewGeneration = streamPreviewGenerationRef.current;
      const [rows, preview] = await Promise.all([
        invoke<ChatTimelinePage>("load_session_timeline", {
          sessionId: session.id,
        }),
        invoke<StreamPreview>("load_session_stream_preview", {
          sessionId: session.id,
          cursor: null,
        }),
      ]);
      const timelineRows = await hydrateToolIcons(rows.items);
      commitTimelineWindow((current) =>
        completeTimelineOpen(current, timelineToken, timelineRows, rows.olderCursor),
      );
      if (previewGeneration === streamPreviewGenerationRef.current) {
        const merged = mergeStreamPreviewDelta(
          streamPreviewRef.current,
          preview,
          null,
        );
        if (merged.applied) {
          commitStreamPreview(merged.preview);
        }
      }
    } catch (caught) {
      commitTimelineWindow((current) =>
        failTimelineOpen(current, timelineToken, errorMessage(caught)),
      );
      if (ownsTimelineRequest(timelineToken)) {
        setError(errorMessage(caught));
      }
    }
  }

  async function openSessionInNewWindow(session: SessionSummary) {
    setSessionMenu(null);
    setError(null);
    try {
      await invoke<void>("open_session_window", { sessionId: session.id });
      finishSessionDetach(session);
    } catch (caught) {
      setError(errorMessage(caught));
    }
  }

  async function dragSessionInNewWindow(session: SessionSummary): Promise<boolean> {
    setSessionMenu(null);
    setError(null);
    try {
      const detached = await invoke<boolean>("begin_session_window_drag", {
        sessionId: session.id,
      });
      if (detached) {
        finishSessionDetach(session);
      }
      return detached;
    } catch (caught) {
      setError(errorMessage(caught));
      return false;
    }
  }

  function finishSessionDetach(session: SessionSummary) {
    const currentView = viewRef.current;
    if (currentView.name === "chat" && currentView.session.id === session.id) {
      setView({ name: "sessions" });
      clearTimelineSession();
      resetStreamPreview();
    }
  }

  async function loadOlderTimeline(session: SessionSummary) {
    let olderToken = beginOlderTimelineRequest();
    if (!olderToken || olderToken.sessionId !== session.id) {
      return [];
    }
    setError(null);
    try {
      const loadedRows: ChatItem[] = [];
      while (olderToken) {
        const requestToken = olderToken;
        const page = await invoke<ChatTimelinePage>("load_session_timeline_before", {
          sessionId: session.id,
          beforeCursor: requestToken.cursor,
        });
        const rows = await hydrateToolIcons(page.items);
        loadedRows.unshift(...rows);
        const next = commitTimelineWindow((current) =>
          completeTimelineOlder(current, requestToken, rows, page.olderCursor),
        );
        if (rows.length > 0 || next.olderCursor == null || next.olderStatus === "error") {
          return loadedRows;
        }
        olderToken = beginOlderTimelineRequest();
      }
      return loadedRows;
    } catch (caught) {
      const failedToken = olderToken;
      let failureApplied = false;
      if (failedToken) {
        commitTimelineWindow((current) => {
          const next = failTimelineOlder(current, failedToken, errorMessage(caught));
          failureApplied = next !== current;
          return next;
        });
      }
      if (failureApplied) {
        setError(errorMessage(caught));
      }
      return [];
    }
  }

  async function openSessionWorkspaceWith(session: SessionSummary, openerId: string) {
    setSessionMenu(null);
    setError(null);
    try {
      await invoke("open_session_workspace_with", {
        request: { sessionId: session.id, openerId },
      });
    } catch (caught) {
      setError(errorMessage(caught));
    }
  }

  async function deleteSession(session: SessionSummary, removeWorkspace: boolean) {
    setSessionMenu(null);
    setDeleteSessionCandidate(null);
    setDeleteWorkspace(false);
    setLoadingSessions(true);
    setError(null);
    try {
      const result = await invoke<DeleteSessionResult>("delete_session", {
        request: { sessionId: session.id, deleteWorkspace: removeWorkspace },
      });
      if (view.name === "chat" && view.session.id === session.id) {
        setView({ name: "sessions" });
        clearTimelineSession();
      }
      await refreshSessions();
      if (result.cleanupErrors.length > 0) {
        setError(result.cleanupErrors.join("\n"));
      }
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setLoadingSessions(false);
    }
  }

  async function renameSession(session: SessionSummary, title: string) {
    const nextTitle = title.trim();
    if (!nextTitle) {
      setError("Session title is required.");
      return;
    }
    setSessionMenu(null);
    setRenameSessionCandidate(null);
    setRenameSessionTitle("");
    setLoadingSessions(true);
    setError(null);
    try {
      await invoke<void>("rename_session", {
        request: { sessionId: session.id, name: nextTitle },
      });
      if (view.name === "chat" && view.session.id === session.id) {
        setView({ name: "chat", session: { ...view.session, title: nextTitle } });
      }
      await refreshSessions();
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setLoadingSessions(false);
    }
  }

  async function openSettings() {
    const previous = view.name === "settings" ? view.previous : view;
    setView({ name: "settings", previous });
    await refreshSettingsOverview(true);
  }

  async function refreshSettingsOverview(showLoading: boolean) {
    if (showLoading) {
      setLoadingSettings(true);
    }
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("load_settings_overview");
      setSettings(overview);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      if (showLoading) {
        setLoadingSettings(false);
      }
    }
  }

  async function saveDesktopSettings(request: SaveDesktopSettingsRequest) {
    setSavingSettings(true);
    setError(null);
    try {
      await invoke<void>("save_desktop_settings", {
        request,
      });
      const overview = await invoke<SettingsOverview>("load_settings_overview");
      setSettings(overview);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSavingSettings(false);
    }
  }

  async function saveConfigSettings(request: SaveConfigSettingsRequest) {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("save_config_settings", {
        request,
      });
      setSettings(overview);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSavingSettings(false);
    }
  }

  async function saveCoreConfig(request: SaveCoreConfigRequest) {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("save_core_config", {
        request,
      });
      setSettings(overview);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSavingSettings(false);
    }
  }

  async function saveProvider(request: SaveProviderRequest): Promise<boolean> {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("save_provider", {
        request,
      });
      setSettings(overview);
      return true;
    } catch (caught) {
      setError(errorMessage(caught));
      return false;
    } finally {
      setSavingSettings(false);
    }
  }

  async function deleteProvider(id: string): Promise<boolean> {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("delete_provider", {
        request: { id },
      });
      setSettings(overview);
      return true;
    } catch (caught) {
      setError(errorMessage(caught));
      return false;
    } finally {
      setSavingSettings(false);
    }
  }

  async function saveModel(request: SaveModelRequest): Promise<boolean> {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("save_model", {
        request,
      });
      setSettings(overview);
      return true;
    } catch (caught) {
      setError(errorMessage(caught));
      return false;
    } finally {
      setSavingSettings(false);
    }
  }

  async function deleteModel(id: string): Promise<boolean> {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("delete_model", {
        request: { id },
      });
      setSettings(overview);
      return true;
    } catch (caught) {
      setError(errorMessage(caught));
      return false;
    } finally {
      setSavingSettings(false);
    }
  }

  async function setDefaultModel(id: string) {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("set_default_model", {
        request: { id },
      });
      setSettings(overview);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSavingSettings(false);
    }
  }

  async function saveMcpServer(request: SaveMcpServerRequest) {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("save_mcp_server", {
        request,
      });
      setSettings(overview);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSavingSettings(false);
    }
  }

  async function installMcpServer(): Promise<boolean> {
    setError(null);
    try {
      const selected = await open({
        directory: false,
        multiple: false,
        filters: [{ name: "MCP server package", extensions: ["zip"] }],
      });
      if (typeof selected !== "string") {
        return false;
      }
      setSavingSettings(true);
      setSettings(await invoke<SettingsOverview>("install_mcp_server", {
        request: { pkgPath: selected },
      }));
      return true;
    } catch (caught) {
      setError(errorMessage(caught));
      return false;
    } finally {
      setSavingSettings(false);
    }
  }

  async function deleteMcpServer(server: McpServerSettings) {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("delete_mcp_server", {
        request: { id: server.id },
      });
      setSettings(overview);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSavingSettings(false);
    }
  }

  async function saveRule(request: { id: number; rule: string }) {
    setSavingSettings(true);
    setError(null);
    try {
      await invoke("save_rule", { request });
      await refreshSettingsOverview(false);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSavingSettings(false);
    }
  }

  async function deleteRule(id: number) {
    setSavingSettings(true);
    setError(null);
    try {
      await invoke("delete_rule", { request: { id } });
      await refreshSettingsOverview(false);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSavingSettings(false);
    }
  }

  async function setMcpServerEnabled(server: McpServerSettings, enabled: boolean) {
    setSavingSettings(true);
    setError(null);
    try {
      const overview = await invoke<SettingsOverview>("set_mcp_server_enabled", {
        request: { id: server.id, enabled },
      });
      setSettings(overview);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setSavingSettings(false);
    }
  }

  async function enterBubbleMode(anchor?: WindowPoint) {
    if (isBubbleWindow || bubbleTransitionRef.current) {
      return;
    }
    bubbleTransitionRef.current = true;
    try {
      await saveSidecarWindowState("main");
      const persistedState = await invoke<PersistedSidecarWindowState>("load_sidecar_window_state");
      const currentState = {
        ...sidecarWindowStateRef.current,
        bubblePosition:
          persistedState.bubblePosition ?? sidecarWindowStateRef.current?.bubblePosition,
      };
      const bubblePosition = currentState.bubblePosition ?? await fallbackBubblePosition(anchor);
      const restoreState = {
        ...currentState,
        bubblePosition,
      };
      sidecarWindowStateRef.current = restoreState;
      setSidecarWindowState(restoreState);
      const bubbleWindow = await Window.getByLabel("bubble");
      if (!bubbleWindow) {
        throw new Error("Bubble window is not available.");
      }
      await prepareBubbleWindow(bubbleWindow);
      await bubbleWindow.setPosition(new PhysicalPosition(bubblePosition.x, bubblePosition.y));
      await bubbleWindow.show();
      await bubbleWindow.setFocus();
      await appWindow.hide();
      await invoke("save_sidecar_window_state", {
        request: {
          state: {
            mode: "bubble",
            bubblePosition,
          },
        },
      });
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      bubbleTransitionRef.current = false;
    }
  }

  async function exitBubbleMode() {
    if (bubbleTransitionRef.current) {
      return;
    }
    bubbleTransitionRef.current = true;
    try {
      if (isBubbleWindow) {
        await saveSidecarWindowState("bubble");
      }
      await invoke("show_main_window_recovering");
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      bubbleTransitionRef.current = false;
    }
  }

  function addPathAttachments(paths: string[], forcedKind?: ComposerAttachmentKind) {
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
    setAttachments((current) => [...current, ...next]);
  }

  function addClipboardImageAttachments(files: File[]) {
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
    setAttachments((current) => [...current, ...next]);
  }

  function removeAttachment(id: string) {
    setAttachments((current) => {
      const removed = current.find((attachment) => attachment.id === id);
      if (removed) {
        revokeAttachmentPreview(removed);
      }
      return current.filter((attachment) => attachment.id !== id);
    });
  }

  function clearAttachments() {
    setAttachments((current) => {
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
    setReferences((current) => {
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
        setError(`At most ${MAX_COMPOSER_REFERENCES} context references are allowed.`);
      }
      return [...current, ...unique.slice(0, available)];
    });
  }

  function removeComposerReference(id: string) {
    setReferences((current) => current.filter((reference) => reference.id !== id));
  }

  function clearComposerReferences() {
    setReferences([]);
    setComposerMention(null);
  }

  function updateComposerMention(text: string, caret: number | null) {
    if (composingRef.current || caret == null) {
      setComposerMention(null);
      return;
    }
    const trigger = findComposerMention(text, caret);
    if (!trigger) {
      setComposerMention(null);
      return;
    }
    setComposerMention({
      ...trigger,
      activeIndex: 0,
    });
  }

  function removeMentionTrigger(trigger: ComposerMentionState, restoreComposerFocus = true) {
    setDraft((current) => `${current.slice(0, trigger.start)}${current.slice(trigger.end)}`);
    setComposerMention(null);
    if (!restoreComposerFocus) {
      return;
    }
    window.requestAnimationFrame(() => {
      const textarea = composerTextareaRef.current;
      textarea?.focus();
      textarea?.setSelectionRange(trigger.start, trigger.start);
    });
  }

  function selectComposerMention(option: ComposerMentionOption) {
    const trigger = composerMention;
    if (!trigger) {
      return;
    }
    // In-app pickers own focus after opening. Restoring the composer on the
    // next frame would override their auto-focused search field.
    removeMentionTrigger(trigger, option.kind === "image-picker");
    selectComposerContextOption(option);
  }

  function selectComposerContextOption(option: ComposerMentionOption) {
    if (option.kind === "image-picker") {
      void chooseComposerImages();
      return;
    }
    if (option.kind === "project-picker") {
      if (view.name === "sessions") {
        setReferencePicker({ kind: "project" });
      }
      return;
    }
    setReferencePicker({
      kind:
        option.kind === "session-picker"
          ? "session"
          : option.kind === "directory-picker"
            ? "directory"
            : "file",
    });
  }

  async function chooseComposerImages() {
    const selected = await open({
      filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif", "svg"] }],
      multiple: true,
    });
    addPathAttachments(normalizeDialogPaths(selected), "image");
  }

  function handleComposerPaste(event: ReactClipboardEvent<HTMLTextAreaElement>) {
    const imageFiles = Array.from(event.clipboardData.items)
      .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
      .map((item) => item.getAsFile())
      .filter((file): file is File => file != null);
    addClipboardImageAttachments(imageFiles);
  }

  function handleCompositionStart() {
    composingRef.current = true;
    setComposerMention(null);
  }

  function handleCompositionEnd(event: ReactCompositionEvent<HTMLTextAreaElement>) {
    composingRef.current = false;
    updateComposerMention(event.currentTarget.value, event.currentTarget.selectionStart);
  }

  function handleComposerKeyDown(event: ReactKeyboardEvent<HTMLTextAreaElement>) {
    if (event.nativeEvent.isComposing || composingRef.current) {
      return;
    }
    if (composerMention) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const direction = event.key === "ArrowDown" ? 1 : -1;
        setComposerMention((current) => {
          if (!current || composerMentionOptions.length === 0) {
            return current;
          }
          const activeIndex =
            (current.activeIndex + direction + composerMentionOptions.length)
            % composerMentionOptions.length;
          return { ...current, activeIndex };
        });
        return;
      }
      if ((event.key === "Enter" || event.key === "Tab") && composerMentionOptions.length > 0) {
        event.preventDefault();
        const option = composerMentionOptions[
          Math.min(composerMention.activeIndex, composerMentionOptions.length - 1)
        ];
        void selectComposerMention(option);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        setComposerMention(null);
        return;
      }
    }
    if (event.key !== "Enter" || event.shiftKey) {
      return;
    }
    // Block submission during IME composition. Relying on
    // `event.nativeEvent.isComposing` alone is not enough — on some
    // Chinese IMEs (and on some Chromium versions on Windows) the
    // candidate-pick Enter fires with `isComposing === false`, which
    // used to leak through and submit the still-empty draft.
    event.preventDefault();
    event.currentTarget.form?.requestSubmit();
  }

  async function submitDraft(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const input = draft.trim();
    if (
      (!input && attachments.length === 0 && references.length === 0) ||
      composerBusy ||
      composerBlockedByInput
    ) {
      return;
    }
    // Synchronous re-entrancy guard. `setSendingInput(true)` is async — by the
    // time React commits it and re-renders the form, a second Enter (e.g. an
    // IME race on a Chinese IME, a keyboard auto-repeat, or HMR re-fire) can
    // already slip past the `composerBusy` check above and call us again.
    // A ref flips immediately, so the second invocation exits before we ever
    // hit `invoke`.
    if (submittingInputRef.current) {
      return;
    }
    submittingInputRef.current = true;

    const activeSessionId = view.name === "chat" ? view.session.id : null;
    const startupRequestId = beginStartupProgress(activeSessionId);
    if (activeSessionId) {
      setAgentPlanState((current) => submitAgentPlanTask(current));
    }
    setSendingInput(true);
    setError(null);
    try {
      const serializedAttachments = await serializeAttachments(attachments);
      // Sending a new message means the user wants to see the resulting turn,
      // even if they previously scrolled up and disabled auto-follow.
      setAutoFollowRequestKey((current) => current + 1);
      if (activeSessionId) {
        clearToolIconCache(activeSessionId);
      }
      const response = await invoke<SendUserInputResponse>("send_user_input", {
        request: {
          sessionId: activeSessionId,
          text: draft,
          sessionContext:
            activeSessionId == null ? serializeProjectContext(projectContext) : null,
          workspaceDir: activeSessionId == null ? newSessionWorkspace : null,
          attachments: serializedAttachments,
          references: serializeReferences(references),
        },
      });
      bindStartupProgressSession(startupRequestId, response.session.id);
      // Keep command success as an idempotent fallback for a running event
      // that raced ahead of the response or was not delivered to this window.
      endStartupProgress(startupRequestId);
      setSessions(response.sessions.slice(0, RECENT_SESSION_LIMIT));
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
        const timelineToken = beginTimelineSession(response.session.id);
        commitTimelineWindow((current) =>
          completeTimelineOpen(
            current,
            timelineToken,
            responseTimeline,
            response.timelineOlderCursor,
          ),
        );
        resetStreamPreview();
      } else {
        const timelineToken = timelineRequestToken(timelineWindowRef.current);
        if (timelineToken) {
          commitTimelineWindow((current) =>
            reconcileTimelineTail(
              current,
              timelineToken,
              responseTimeline,
              response.timelineOlderCursor,
            ),
          );
        }
        resetStreamPreview();
      }
      setView({ name: "chat", session: response.session });
      setDraft("");
      clearAttachments();
      clearComposerReferences();
      setProjectContext(null);
      setNewSessionWorkspace(null);
      console.log("[submitDraft] pre-refresh", {
        wasOnHome,
        newSessionId: response.session.id,
        activeIdBefore: activeSessionIdRef.current,
      });
      if (wasOnHome) {
        await refreshChatSession(response.session.id, true);
        // `response.sessions` updates the flat Sessions tab immediately, but
        // project groups are backed by their own paged cache. Refresh both
        // sources explicitly after creating a session so a missed or early
        // data-changed event cannot leave Projects showing stale contents.
        await refreshSessions();
        console.log("[submitDraft] post-refresh", {
          activeIdAfter: activeSessionIdRef.current,
        });
      }
    } catch (caught) {
      // Surface the failure to the dev console so we can see *why* the
      // redirect to the chat view didn't happen — the `setError` banner is
      // ephemeral and easy to miss on the home screen.
      console.error("[submitDraft] send failed", caught);
      if (activeSessionId) {
        setAgentPlanState((current) => cancelAgentPlanTaskSubmission(current));
      }
      endStartupProgress(startupRequestId);
      setError(errorMessage(caught));
    } finally {
      submittingInputRef.current = false;
      setSendingInput(false);
    }
  }

  async function interruptActiveSession() {
    if (view.name !== "chat" || interruptingInput) {
      return;
    }
    setInterruptingInput(true);
    setError(null);
    try {
      await invoke("interrupt_session", {
        request: { sessionId: view.session.id },
      });
      await refreshChatSession(view.session.id, false);
    } catch (caught) {
      setError(errorMessage(caught));
      await refreshChatSession(view.session.id, true);
    } finally {
      setInterruptingInput(false);
    }
  }

  async function stopSessionAgent(session: SessionSummary) {
    if (stoppingSessionId) {
      return;
    }
    setSessionMenu(null);
    setStoppingSessionId(session.id);
    setError(null);
    try {
      await invoke("stop_session", {
        request: { sessionId: session.id },
      });
      setSessions((current) =>
        current.map((item) =>
          item.id === session.id
            ? { ...item, agentLiveStatus: "dead" }
            : item,
        ),
      );
      setAgentRunSnapshots((current) => {
        if (!(session.id in current)) {
          return current;
        }
        const next = { ...current };
        delete next[session.id];
        return next;
      });
      setContextRecoverySnapshots((current) =>
        clearContextRecovery(current, session.id),
      );
      setStartupProgress((current) =>
        current?.sessionId === session.id ? null : current,
      );
      if (streamPreviewRef.current?.sessionId === session.id) {
        resetStreamPreview();
      }
      await refreshSessions();
    } catch (caught) {
      setError(errorMessage(caught));
      await refreshSessions();
    } finally {
      setStoppingSessionId((current) => current === session.id ? null : current);
    }
  }

  // Send an empty input through the normal session path. This resumes a live
  // agent or recreates a stopped one before continuing the unfinished turn.
  async function handleResumeSession() {
    if (view.name !== "chat") {
      return;
    }
    const sessionId = view.session.id;
    setResumingSessionId(sessionId);
    setError(null);
    try {
      clearToolIconCache(sessionId);
      await invoke("resume_session", {
        request: { sessionId },
      });
      await refreshChatSession(sessionId, false);
    } catch (caught) {
      setStartupProgress((current) =>
        finishStartupForSession(current, sessionId),
      );
      setError(errorMessage(caught));
      await refreshChatSession(sessionId, true);
    } finally {
      setResumingSessionId((current) => current === sessionId ? null : current);
    }
  }

  // Called from the user-bubble reset button → after the confirmation
  // dialog accepts, drop every conversation row at or after `item.id`
  // and seed the composer with the truncated prompt so the user can
  // edit and resend.
  async function handleConfirmTruncate(item: ChatItem) {
    if (view.name !== "chat") {
      return;
    }
    setTruncating(true);
    setError(null);
    try {
      const page = await invoke<ChatPage>("truncate_conversation", {
        request: { sessionId: view.session.id, startId: item.id },
      });
      const timelineRows = await hydrateToolIcons(page.items);
      commitTimelineWindow((current) =>
        replaceTimelineAfterTruncate(current, view.session.id, timelineRows),
      );
      // Pre-populate the composer with the truncated prompt. We don't
      // reconstruct attachments across resets — the user's intent is
      // usually "tweak the wording and retry", and re-uploading is the
      // safe default.
      setDraft(item.content || "");
      setAttachments([]);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setTruncating(false);
      setPendingTruncate(null);
    }
  }

  const title =
    view.name === "sessions"
      ? "Sessions"
      : view.name === "chat"
        ? view.session.title
        : view.name === "sessionManagement"
          ? "Session management"
          : view.name === "childTimeline"
            ? view.child.title
            : "";

  if (isBubbleWindow) {
    return (
      <BubbleView
        hasRunningSession={sessions.some((session) => session.status === "running")}
        restore={() => void exitBubbleMode()}
      />
    );
  }

  return (
    <main
      className="sidecar-shell flex h-screen w-screen flex-col overflow-hidden bg-zinc-950 text-zinc-100"
      data-dolores-app-ready="true"
      data-theme={theme === "light-glass" ? "light" : theme}
      data-glass-style={theme === "light-glass" ? "light-glass" : undefined}
      onContextMenu={(event) => event.preventDefault()}
    >
      <WindowResizeHandles />
      <WindowTitleBar
        enterBubbleMode={(anchor) => void enterBubbleMode(anchor)}
        goHome={() => {
          setView({ name: "sessions" });
          clearTimelineSession();
        }}
        isHome={view.name === "sessions"}
        sessionWindow={isSessionWindow}
        openSettings={() => void openSettings()}
        setTheme={setTheme}
        theme={theme}
      />
      {view.name !== "sessions" ? (
        <header
          className={`sidecar-toolbar flex h-10 shrink-0 items-center gap-2 border-b border-zinc-800 px-2 ${view.name === "settings" ? "settings-navigation-header" : ""}`}
        >
        {!(isSessionWindow && view.name === "chat") ? (
          <button
            type="button"
            className={`grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100 ${view.name === "settings" ? "settings-navigation-back" : ""}`}
            title="Back"
            aria-label="Back"
            onClick={() => {
              if (view.name === "settings") {
                setView(view.previous);
              } else if (view.name === "childTimeline") {
                setView({
                  name: "sessionManagement",
                  session: view.parent,
                  tab: "childSessions",
                  origin: view.managementOrigin,
                });
              } else if (view.name === "sessionManagement") {
                if (view.origin === "chat") {
                  const session = view.session;
                  setView({ name: "chat", session });
                  void refreshChatSession(session.id, true);
                } else {
                  setView({ name: "sessions" });
                }
              } else {
                setView({ name: "sessions" });
                clearTimelineSession();
              }
            }}
          >
            <ArrowLeft size={15} strokeWidth={2} aria-hidden="true" />
          </button>
        ) : null}
        {view.name === "settings" ? (
          <SettingsTabs activeTab={settingsTab} onChange={setSettingsTab} />
        ) : (
          <div
            className="min-w-0 flex-1 truncate text-sm font-medium"
            title={view.name === "chat" ? view.session.title : undefined}
          >
            {title}
          </div>
        )}
        {view.name === "chat" && view.session.workspace.trim() ? (
          <WorkspaceOpenButton
            openers={settings?.workspaceOpeners ?? FALLBACK_WORKSPACE_OPENERS}
            onOpen={(openerId) => void openSessionWorkspaceWith(view.session, openerId)}
          />
        ) : null}
        {view.name === "chat" ? (
          <SessionActionsMenu
            onOpenManagement={() =>
              setView({
                name: "sessionManagement",
                session: view.session,
                tab: "resources",
                origin: "chat",
              })
            }
          />
        ) : null}
        {view.name === "settings" ? (
          <button
            type="button"
            className="settings-navigation-refresh grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-60"
            title="Refresh settings"
            aria-label="Refresh settings"
            onClick={() => void openSettings()}
            disabled={loadingSettings}
          >
            <RefreshCw size={14} aria-hidden="true" />
          </button>
        ) : null}
        {view.name === "sessionManagement" || view.name === "childTimeline" ? (
          <button
            type="button"
            className="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
            title="Refresh"
            aria-label="Refresh"
            onClick={() => setSessionViewRefreshKey((current) => current + 1)}
          >
            <RefreshCw size={14} aria-hidden="true" />
          </button>
        ) : null}
        </header>
      ) : null}

      {isSessionWindow && view.name === "sessions" ? (
        <section className="min-h-0 flex-1 overflow-auto px-3 py-4">
          <EmptyState
            text={dedicatedSessionUnavailable ? "Session unavailable" : "Loading session..."}
          />
        </section>
      ) : view.name === "sessions" ? (
        <SessionListView
          loading={loadingSessions}
          loadingProjects={loadingProjects}
          onSessionContextMenu={(event, session) => {
            event.preventDefault();
            setSessionMenu({ x: event.clientX, y: event.clientY, session });
          }}
          query={query}
          recentSessions={sessions}
          projects={projects}
          projectSessions={projectSessions}
          projectCollapseOverrides={projectCollapseOverrides}
          setQuery={(value) => {
            setQuery(value);
          }}
          loadMoreProjectSessions={(projectId) => void loadMoreProjectSessions(projectId)}
          toggleProject={toggleProjectGroup}
          chooseProjectWorkspace={setProjectWorkspaceCandidate}
          addSessionContext={addHomeSessionContext}
          openSession={(session) => void openSession(session)}
          openSessionInNewWindow={(session) => void openSessionInNewWindow(session)}
          dragSessionInNewWindow={dragSessionInNewWindow}
        />
      ) : view.name === "settings" ? (
        <SettingsView
          activeTab={settingsTab}
          deleteMcpServer={(server) => void deleteMcpServer(server)}
          installMcpServer={() => installMcpServer()}
          overview={settings}
          loading={loadingSettings}
          saving={savingSettings}
          saveConfigSettings={(request) => void saveConfigSettings(request)}
          saveCoreConfig={saveCoreConfig}
          saveDesktopSettings={saveDesktopSettings}
          deleteModel={deleteModel}
          deleteProvider={deleteProvider}
          saveModel={saveModel}
          saveMcpServer={(request) => void saveMcpServer(request)}
          saveProvider={saveProvider}
          saveRule={(request) => void saveRule(request)}
          deleteRule={(id) => void deleteRule(id)}
          setDefaultModel={(id) => void setDefaultModel(id)}
          setMcpServerEnabled={(server, enabled) => void setMcpServerEnabled(server, enabled)}
        />
      ) : view.name === "sessionManagement" ? (
        <SessionManagementView
          activeTab={view.tab}
          childSessionOffset={childSessionOffset}
          refreshKey={sessionViewRefreshKey}
          session={view.session}
          onChildSessionOffsetChange={setChildSessionOffset}
          onTabChange={(tab) => {
            if (tab === "childSessions" && view.tab !== "childSessions") {
              setChildSessionOffset(0);
            }
            setView({
              name: "sessionManagement",
              session: view.session,
              tab,
              origin: view.origin,
            });
          }}
          openChild={(child) =>
            setView({
              name: "childTimeline",
              parent: view.session,
              child,
              managementOrigin: view.origin,
            })
          }
        />
      ) : view.name === "childTimeline" ? (
        <ReadOnlyChildTimelineView
          child={view.child}
          refreshKey={sessionViewRefreshKey}
          theme={theme}
        />
      ) : (
        <ChatView
          autoFollowRequestKey={autoFollowRequestKey}
          contextRecovery={contextRecoverySnapshots[view.session.id] ?? null}
          runFailure={agentRunFailures[view.session.id] ?? null}
          runIsRunning={activeSessionRunning || resumingSessionId === view.session.id}
          hasOlder={hasOlderTimeline}
          firstItemIndex={timelineWindow.firstItemIndex}
          loading={loadingTimeline}
          loadingOlder={loadingOlderTimeline}
          loadOlder={() => loadOlderTimeline(view.session)}
          olderError={timelineWindow.olderError}
          session={view.session}
          streamPreview={streamPreview}
          theme={theme}
          timeline={timeline}
          onRequestTruncate={(item) => setPendingTruncate(item)}
          onContinueFromTail={() => void handleResumeSession()}
        />
      )}

      {view.name === "chat" || (!isSessionWindow && view.name === "sessions") ? (
        <footer className="sidecar-composer-footer shrink-0 p-2">
          {view.name === "chat" && pendingAgentInput.length > 0 ? (
            <div className="mb-2 space-y-2">
              {pendingAgentInput.map((request) => (
                <AgentInputPanel
                  key={request.id}
                  request={request}
                  resolving={resolvingAgentInputId === request.id}
                  onAnswer={(answer) => void answerAgentInput(request.id, answer)}
                  onCancel={() => void cancelAgentInput(request.id)}
                />
              ))}
            </div>
          ) : null}
          {view.name === "chat" && agentPlanState.visible && agentPlanState.plan ? (
            <AgentPlanPanel
              plan={agentPlanState.plan}
              collapsed={agentPlanState.collapsed}
              terminalState={agentPlanState.terminalState}
              onToggle={() => setAgentPlanState((current) => toggleAgentPlan(current))}
            />
          ) : null}
          <form
            className="sidecar-composer relative rounded-lg bg-zinc-900 transition-shadow"
            onSubmit={submitDraft}
          >
            {composerMention ? (
              <ComposerMentionMenu
                activeIndex={Math.min(
                  composerMention.activeIndex,
                  Math.max(0, composerMentionOptions.length - 1),
                )}
                options={composerMentionOptions}
                query={composerMention.query}
                onActiveIndexChange={(activeIndex) =>
                  setComposerMention((current) =>
                    current ? { ...current, activeIndex } : current,
                  )
                }
                onSelect={(option) => void selectComposerMention(option)}
              />
            ) : null}
            <ComposerReferenceTray
              showProjectPicker={view.name === "sessions"}
              project={view.name === "sessions" ? projectContext : null}
              references={references}
              openProjectPicker={() => setReferencePicker({ kind: "project" })}
              removeProject={() => {
                setProjectContext(null);
                setNewSessionWorkspace(null);
              }}
              removeReference={removeComposerReference}
            />
            <AttachmentTray attachments={attachments} removeAttachment={removeAttachment} />
            <textarea
              ref={composerTextareaRef}
              className="min-h-16 max-h-48 w-full resize-none overflow-y-hidden bg-transparent px-3 py-2 text-sm outline-none placeholder:text-zinc-500"
              placeholder={
                composerBlockedByInput
                  ? "Answer the pending question to continue"
                  : view.name === "chat"
                  ? "Reply to this session... Type @ to add context"
                  : "Start a new task... Type @ to add context"
              }
              disabled={composerBlockedByInput}
              value={draft}
              onChange={(event) => {
                setDraft(event.target.value);
                updateComposerMention(event.target.value, event.target.selectionStart);
              }}
              onSelect={(event) =>
                updateComposerMention(event.currentTarget.value, event.currentTarget.selectionStart)
              }
              onBlur={() => window.setTimeout(() => setComposerMention(null), 0)}
              onKeyDown={handleComposerKeyDown}
              onCompositionStart={handleCompositionStart}
              onCompositionEnd={handleCompositionEnd}
              onPaste={handleComposerPaste}
            />
            <div className="flex h-9 items-center gap-1 px-2">
              <ComposerAddMenu
                options={
                  view.name === "sessions"
                    ? COMPOSER_CONTEXT_OPTIONS
                    : COMPOSER_CONTEXT_OPTIONS.filter(
                        (option) => option.kind !== "project-picker",
                      )
                }
                onSelect={selectComposerContextOption}
              />
              <div className="min-w-0 flex-1" />
              {view.name === "chat" ? <UsageIndicator usage={latestUsage} /> : null}
              <ComposerModelSelect
                models={settings?.models ?? []}
                providers={settings?.providers ?? []}
                session={view.name === "chat" ? view.session : null}
                saving={savingSettings}
                saveModelAdditionalParams={async (model, params) => {
                  await saveModel(saveModelRequestFromSettings(model, params));
                }}
                setDefaultModel={setDefaultModel}
              />
              <button
                type={composerBusy || composerBlockedByInput ? "button" : "submit"}
                className={
                  composerBusy
                    ? "ml-1 grid size-7 shrink-0 place-items-center rounded-full bg-rose-500/90 text-white hover:bg-rose-400 disabled:cursor-wait disabled:opacity-60"
                    : "ml-1 grid size-7 shrink-0 place-items-center rounded-full bg-zinc-200 text-zinc-950 hover:bg-white disabled:cursor-wait disabled:opacity-60"
                }
                title={
                  composerBusy
                    ? interruptingInput
                      ? "Stopping"
                      : activeSessionRunning
                        ? "Stop response"
                        : "Starting response"
                    : composerBlockedByInput
                      ? "Waiting for your answer"
                      : "Send"
                }
                aria-label={composerBusy ? "Stop response" : composerBlockedByInput ? "Waiting for answer" : "Send"}
                disabled={
                  interruptingInput ||
                  (composerBusy && !activeSessionRunning) ||
                  (!composerBusy && composerBlockedByInput)
                }
                onClick={activeSessionRunning ? () => void interruptActiveSession() : undefined}
              >
                {composerBusy ? (
                  <CircleStop size={16} strokeWidth={2.5} aria-hidden="true" />
                ) : (
                  <SendHorizontal size={16} strokeWidth={2.6} aria-hidden="true" />
                )}
              </button>
            </div>
          </form>
        </footer>
      ) : null}

      {sessionMenu ? (
        <SessionContextMenu
          menu={sessionMenu}
          openers={settings?.workspaceOpeners ?? FALLBACK_WORKSPACE_OPENERS}
          openWorkspaceWith={(session, openerId) =>
            void openSessionWorkspaceWith(session, openerId)
          }
          openInNewWindow={(session) => void openSessionInNewWindow(session)}
          requestRename={(session) => {
            setSessionMenu(null);
            setRenameSessionTitle(session.title);
            setRenameSessionCandidate(session);
          }}
          requestManagement={(session) => {
            setSessionMenu(null);
            setView({
              name: "sessionManagement",
              session,
              tab: "resources",
              origin: view.name === "chat" ? "chat" : "sessions",
            });
          }}
          requestStop={(session) => void stopSessionAgent(session)}
          stoppingSessionId={stoppingSessionId}
          requestDelete={(session) => {
            setSessionMenu(null);
            setDeleteWorkspace(false);
            setDeleteSessionCandidate(session);
          }}
        />
      ) : null}

      {deleteSessionCandidate ? (
        <DeleteSessionDialog
          deleteWorkspace={deleteWorkspace}
          session={deleteSessionCandidate}
          setDeleteWorkspace={setDeleteWorkspace}
          onCancel={() => {
            setDeleteSessionCandidate(null);
            setDeleteWorkspace(false);
          }}
          onConfirm={() => void deleteSession(deleteSessionCandidate, deleteWorkspace)}
        />
      ) : null}

      {renameSessionCandidate ? (
        <RenameSessionDialog
          session={renameSessionCandidate}
          title={renameSessionTitle}
          setTitle={setRenameSessionTitle}
          onCancel={() => {
            setRenameSessionCandidate(null);
            setRenameSessionTitle("");
          }}
          onConfirm={() => void renameSession(renameSessionCandidate, renameSessionTitle)}
        />
      ) : null}

      {pendingTruncate ? (
        <TruncateConversationDialog
          item={pendingTruncate}
          busy={truncating}
          onCancel={() => setPendingTruncate(null)}
          onConfirm={() => void handleConfirmTruncate(pendingTruncate)}
        />
      ) : null}

      {referencePicker?.kind === "project" && view.name === "sessions" ? (
        <ProjectPickerDialog
          current={projectContext}
          onCancel={() => setReferencePicker(null)}
          onProjectCreated={() => void refreshSessions()}
          onSelect={(project) => {
            setProjectContext(project);
            setNewSessionWorkspace(null);
            setReferencePicker(null);
            window.requestAnimationFrame(() => composerTextareaRef.current?.focus());
          }}
        />
      ) : null}

      {referencePicker?.kind === "session" ? (
        <SessionReferencePickerDialog
          excludeSessionIds={[
            ...(activeSessionId ? [activeSessionId] : []),
            ...references.flatMap((reference) =>
              reference.sessionId ? [reference.sessionId] : [],
            ),
          ]}
          onCancel={() => setReferencePicker(null)}
          onSelect={(session) => {
            if (view.name === "sessions") {
              const project = projects.find((candidate) => candidate.id === session.projectId);
              if (project) {
                addHomeSessionContext(project, session);
              } else {
                addSessionReference(session);
              }
            } else {
              addSessionReference(session);
            }
            setReferencePicker(null);
          }}
        />
      ) : null}

      {referencePicker?.kind === "file" || referencePicker?.kind === "directory" ? (
        <FileReferencePickerDialog
          initialPath={view.name === "chat" ? view.session.workspace : ""}
          mode={referencePicker.kind}
          onCancel={() => setReferencePicker(null)}
          onSelect={(paths) => {
            addComposerReferences(
              paths.map((path) => ({
                id: createAttachmentId(),
                kind: referencePicker.kind === "directory" ? "directory" : "file",
                label: fileNameFromPath(path),
                path,
              })),
            );
            setReferencePicker(null);
          }}
        />
      ) : null}

      {addProjectDraft ? (
        <AddProjectDialog
          draft={addProjectDraft}
          saving={creatingProject}
          onCancel={() => setAddProjectDraft(null)}
          onChange={setAddProjectDraft}
          onConfirm={() => void saveNewProject(addProjectDraft)}
        />
      ) : null}

      {projectWorkspaceCandidate ? (
        <ProjectWorkspaceDialog
          project={projectWorkspaceCandidate}
          onCancel={() => setProjectWorkspaceCandidate(null)}
          onConfirm={(workspace) =>
            confirmHomeProjectWorkspace(projectWorkspaceCandidate, workspace)
          }
        />
      ) : null}

      {startupProgress && visibleStartupRequestId === startupProgress.requestId ? (
        <StartupProgressDialog progress={startupProgress} />
      ) : null}

      {error ? <ErrorToast message={error} onClose={() => setError(null)} /> : null}
    </main>
  );
}

function AgentPlanPanel({
  plan,
  collapsed,
  terminalState,
  onToggle,
}: {
  plan: AgentPlan;
  collapsed: boolean;
  terminalState: "completed" | "failed" | null;
  onToggle: () => void;
}) {
  const panelRef = useRef<HTMLElement | null>(null);
  const [hovered, setHovered] = useState(false);
  const [focusWithin, setFocusWithin] = useState(false);
  const pinned = !collapsed;
  const expanded = pinned || hovered || focusWithin;
  const inProgressIndex = plan.items.findIndex((item) => item.status === "in_progress");
  const firstPendingIndex = plan.items.findIndex((item) => item.status === "pending");
  const allItemsCompleted = plan.items.every((item) => item.status === "completed");
  const currentIndex =
    inProgressIndex >= 0
      ? inProgressIndex
      : firstPendingIndex >= 0
        ? firstPendingIndex
        : Math.max(plan.items.length - 1, 0);
  const runStatus = terminalState === "failed"
    ? "Failed"
    : terminalState === "completed"
      ? "Completed"
      : inProgressIndex >= 0 || allItemsCompleted
        ? "Running"
        : "Pending";

  useEffect(() => {
    if (!pinned) {
      return;
    }
    const handlePointerDown = (event: PointerEvent) => {
      if (!panelRef.current?.contains(event.target as Node)) {
        onToggle();
      }
    };
    document.addEventListener("pointerdown", handlePointerDown, true);
    return () => document.removeEventListener("pointerdown", handlePointerDown, true);
  }, [onToggle, pinned]);

  return (
    <section
      ref={panelRef}
      className="sidecar-agent-plan relative z-30 mb-2 flex justify-center"
      aria-label="Current plan"
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onFocusCapture={(event) => {
        if ((event.target as HTMLElement).matches(":focus-visible")) {
          setFocusWithin(true);
        }
      }}
      onBlurCapture={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) {
          setFocusWithin(false);
        }
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape" && pinned) {
          event.stopPropagation();
          onToggle();
        }
      }}
    >
      <button
        type="button"
        className={`agent-plan-toggle agent-plan-run-${runStatus.toLowerCase()}`}
        aria-expanded={expanded}
        aria-label={`Step ${currentIndex + 1} of ${plan.items.length}, ${runStatus}`}
        onClick={onToggle}
      >
        <span className="agent-plan-run-dot" aria-hidden="true" />
        <span>Step {currentIndex + 1}/{plan.items.length}</span>
      </button>
      {expanded ? (
        <div className="agent-plan-popover" role="region" aria-label="Task list">
          <ol className="agent-plan-list">
            {plan.items.map((item, index) => (
              <li
                key={`${index}:${item.step}`}
                className={`agent-plan-item agent-plan-item-${item.status} ${terminalState === "failed" && item.status === "in_progress" ? "agent-plan-item-failed" : ""}`}
              >
                <span className="agent-plan-status" aria-hidden="true">
                  {item.status === "completed" ? (
                    <CheckCircle2 size={14} />
                  ) : terminalState === "failed" && item.status === "in_progress" ? (
                    <CircleAlert size={14} />
                  ) : item.status === "in_progress" ? (
                    <LoaderCircle size={14} className="animate-spin" />
                  ) : (
                    <Circle size={14} />
                  )}
                </span>
                <span className="agent-plan-step">{item.step}</span>
                <span className="sr-only">
                  {item.status === "completed"
                    ? "Completed"
                    : terminalState === "failed" && item.status === "in_progress"
                      ? "Failed"
                      : item.status === "in_progress"
                        ? "Running"
                        : "Pending"}
                </span>
              </li>
            ))}
          </ol>
        </div>
      ) : null}
    </section>
  );
}

function AgentInputPanel({
  request,
  resolving,
  onAnswer,
  onCancel,
}: {
  request: AgentInputRequest;
  resolving: boolean;
  onAnswer: (answer: Record<string, string>) => void;
  onCancel: () => void;
}) {
  const [selected, setSelected] = useState<Record<string, string>>({});
  const [custom, setCustom] = useState<Record<string, string>>({});
  const answers = Object.fromEntries(
    request.questions.flatMap((question) => {
      const freeForm = custom[question.id]?.trim();
      const value = freeForm || selected[question.id];
      return value ? [[question.id, value]] : [];
    }),
  );
  const complete = Object.keys(answers).length === request.questions.length;

  return (
    <form
      className="rounded-md border border-sky-500/40 bg-zinc-900 p-3 shadow-sm"
      onSubmit={(event) => {
        event.preventDefault();
        if (complete && !resolving) {
          onAnswer(answers);
        }
      }}
    >
      <div className="space-y-3">
        {request.questions.map((question) => (
          <fieldset key={question.id} disabled={resolving}>
            <legend className="mb-1 text-xs font-medium text-zinc-300">{question.header}</legend>
            <p className="mb-2 text-sm text-zinc-100">{question.question}</p>
            <div className="space-y-1.5">
              {question.options.map((option) => (
                <label key={option.label} className="flex cursor-pointer items-start gap-2 rounded px-1 py-1 hover:bg-zinc-800">
                  <input
                    type="radio"
                    name={`${request.id}:${question.id}`}
                    className="mt-1 accent-sky-500"
                    checked={selected[question.id] === option.label && !custom[question.id]?.trim()}
                    onChange={() => {
                      setSelected((current) => ({ ...current, [question.id]: option.label }));
                      setCustom((current) => ({ ...current, [question.id]: "" }));
                    }}
                  />
                  <span className="min-w-0">
                    <span className="block text-xs text-zinc-200">{option.label}</span>
                    <span className="block text-[11px] leading-4 text-zinc-500">{option.description}</span>
                  </span>
                </label>
              ))}
              <input
                type="text"
                value={custom[question.id] ?? ""}
                maxLength={2000}
                className="mt-1 w-full rounded border border-zinc-700 bg-zinc-950 px-2 py-1.5 text-xs outline-none focus:border-sky-500"
                placeholder="Other response"
                onChange={(event) => setCustom((current) => ({
                  ...current,
                  [question.id]: event.target.value,
                }))}
              />
            </div>
          </fieldset>
        ))}
      </div>
      <div className="mt-3 flex justify-end gap-2">
        <button
          type="button"
          className="grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100 disabled:opacity-50"
          title="Cancel request"
          aria-label="Cancel request"
          disabled={resolving}
          onClick={onCancel}
        >
          <X size={15} />
        </button>
        <button
          type="submit"
          className="inline-flex h-7 items-center gap-1 rounded bg-sky-500 px-2.5 text-xs font-medium text-white hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-50"
          disabled={!complete || resolving}
        >
          {resolving ? <LoaderCircle size={13} className="animate-spin" /> : <Check size={13} />}
          Submit
        </button>
      </div>
    </form>
  );
}

function ComposerAddMenu({
  options,
  onSelect,
}: {
  options: ComposerMentionOption[];
  onSelect: (option: ComposerMentionOption) => void;
}) {
  const [openMenu, setOpenMenu] = useState(false);
  const menuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!openMenu) {
      return;
    }
    function closeMenu(event: MouseEvent) {
      if (!menuRef.current?.contains(event.target as Node)) {
        setOpenMenu(false);
      }
    }
    window.addEventListener("mousedown", closeMenu);
    return () => window.removeEventListener("mousedown", closeMenu);
  }, [openMenu]);

  return (
    <div ref={menuRef} className="relative">
      <button
        type="button"
        className="grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100"
        title="Add"
        aria-label="Add"
        onClick={() => setOpenMenu((value) => !value)}
      >
        <Plus size={16} aria-hidden="true" />
      </button>
      {openMenu ? (
        <div className="floating-menu-surface composer-add-menu absolute bottom-9 left-0 z-20 w-72 overflow-hidden rounded-lg border border-zinc-700 bg-zinc-950 p-1.5 shadow-xl">
          <div className="px-2 pb-1 pt-0.5 text-[10px] uppercase tracking-wide text-zinc-500">
            Add context
          </div>
          {options.map((option) => (
            <button
              key={option.id}
              type="button"
              className="flex w-full items-center gap-2 rounded-md px-2 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"
              onClick={() => {
                setOpenMenu(false);
                onSelect(option);
              }}
            >
              <ComposerContextOptionIcon option={option} />
              <span className="min-w-0 flex-1">
                <span className="block truncate font-medium">{option.label}</span>
                <span className="mt-0.5 block truncate text-[10px] text-zinc-500">
                  {option.detail}
                </span>
              </span>
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}

function ComposerMentionMenu({
  activeIndex,
  onActiveIndexChange,
  onSelect,
  options,
  query,
}: {
  activeIndex: number;
  onActiveIndexChange: (index: number) => void;
  onSelect: (option: ComposerMentionOption) => void;
  options: ComposerMentionOption[];
  query: string;
}) {
  return (
    <div
      className="floating-menu-surface absolute bottom-full left-0 z-40 mb-2 max-h-72 w-full overflow-y-auto rounded-lg border border-zinc-700 bg-zinc-950 p-1.5 shadow-2xl"
      role="listbox"
      aria-label="Add context reference"
      onMouseDown={(event) => event.preventDefault()}
    >
      <div className="px-2 pb-1 pt-0.5 text-[10px] uppercase tracking-wide text-zinc-500">
        Add context
      </div>
      {options.map((option, index) => (
        <div key={option.id}>
          <button
            type="button"
            className={
              index === activeIndex
                ? "flex w-full items-center gap-2 rounded-md bg-sky-500/10 px-2 py-2 text-left text-xs text-sky-100"
                : "flex w-full items-center gap-2 rounded-md px-2 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"
            }
            role="option"
            aria-selected={index === activeIndex}
            onMouseEnter={() => onActiveIndexChange(index)}
            onClick={() => onSelect(option)}
          >
            <ComposerContextOptionIcon option={option} />
            <span className="min-w-0 flex-1">
              <span className="block truncate font-medium">{option.label}</span>
              <span className="mt-0.5 block truncate text-[10px] text-zinc-500">
                {option.detail}
              </span>
            </span>
          </button>
        </div>
      ))}
      {options.length === 0 ? (
        <div className="px-2 pb-2 pt-2 text-[11px] text-zinc-500">
          {query ? "No matching categories" : "No context categories available"}
        </div>
      ) : null}
    </div>
  );
}

function ComposerContextOptionIcon({ option }: { option: ComposerMentionOption }) {
  return (
    <span className="grid size-7 shrink-0 place-items-center rounded-md bg-zinc-900 text-zinc-400">
      {option.kind === "project-picker" ? (
        <ProjectFolderIcon />
      ) : option.kind === "session-picker" ? (
        <MessageSquare size={14} aria-hidden="true" />
      ) : option.kind === "image-picker" ? (
        <Image size={14} aria-hidden="true" />
      ) : option.kind === "directory-picker" ? (
        <FolderOpen size={14} aria-hidden="true" />
      ) : (
        <File size={14} aria-hidden="true" />
      )}
    </span>
  );
}

function ProjectFolderIcon({ expanded = false }: { expanded?: boolean }) {
  const Icon = expanded ? FolderOpen : Folder;
  return <Icon size={14} className="shrink-0 text-zinc-500" aria-hidden="true" />;
}

function ProjectPickerDialog({
  current,
  onCancel,
  onSelect,
  onProjectCreated,
}: {
  current: ProjectContext | null;
  onCancel: () => void;
  onSelect: (project: ProjectContext) => void;
  onProjectCreated: (project: ProjectSummary) => void;
}) {
  const [mode, setMode] = useState<"list" | "draft">("list");
  const [projects, setProjects] = useState<ProjectSummary[]>([]);
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState("");
  const [draft, setDraft] = useState<AddProjectDraft>({ name: "", path: "" });
  const [creatingProject, setCreatingProject] = useState(false);
  const [createError, setCreateError] = useState("");
  const [activeProjectIndex, setActiveProjectIndex] = useState(0);
  const projectOptionRefs = useRef<Record<string, HTMLButtonElement | null>>({});

  useEffect(() => {
    let cancelled = false;
    void invoke<ProjectSummary[]>("list_projects")
      .then((items) => {
        if (!cancelled) {
          setProjects(items);
        }
      })
      .catch((caught) => {
        if (!cancelled) {
          setLoadError(errorMessage(caught));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    function closeOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key !== "Escape") {
        return;
      }
      if (creatingProject) {
        return;
      }
      if (mode === "draft") {
        returnToProjectList();
      } else {
        onCancel();
      }
    }
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [creatingProject, mode, onCancel]);

  function beginProjectDraft() {
    setDraft({ name: "", path: "" });
    setCreateError("");
    setMode("draft");
  }

  function returnToProjectList() {
    if (creatingProject) {
      return;
    }
    setCreateError("");
    setMode("list");
  }

  async function createAndSelectProject() {
    setCreatingProject(true);
    setCreateError("");
    try {
      const project = await invoke<ProjectSummary>("create_project", {
        request: { name: draft.name.trim(), rootPath: draft.path.trim() },
      });
      onProjectCreated(project);
      onSelect(projectContextFromProject(project));
    } catch (caught) {
      setCreateError(errorMessage(caught));
    } finally {
      setCreatingProject(false);
    }
  }

  const normalizedQuery = query.trim().toLocaleLowerCase();
  const visibleProjects = useMemo(
    () => projects.filter((project) => {
      if (!normalizedQuery) {
        return true;
      }
      return `${project.name}\n${project.rootPath ?? ""}`
        .toLocaleLowerCase()
        .includes(normalizedQuery);
    }),
    [normalizedQuery, projects],
  );

  useEffect(() => {
    setActiveProjectIndex((current) =>
      visibleProjects.length === 0 ? 0 : Math.min(current, visibleProjects.length - 1),
    );
  }, [visibleProjects]);

  useEffect(() => {
    const activeProject = visibleProjects[activeProjectIndex];
    if (activeProject) {
      projectOptionRefs.current[activeProject.id]?.scrollIntoView({ block: "nearest" });
    }
  }, [activeProjectIndex, visibleProjects]);

  function handleProjectSearchKeyDown(event: ReactKeyboardEvent<HTMLInputElement>) {
    if (event.nativeEvent.isComposing || visibleProjects.length === 0) {
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const direction = event.key === "ArrowDown" ? 1 : -1;
      setActiveProjectIndex((current) =>
        movePickerActiveIndex(current, visibleProjects.length, direction),
      );
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      const project = visibleProjects[Math.min(activeProjectIndex, visibleProjects.length - 1)];
      onSelect(projectContextFromProject(project));
    }
  }

  return (
    <div
      className="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="project-picker-title"
      onMouseDown={() => {
        if (!creatingProject) {
          onCancel();
        }
      }}
    >
      <div
        className="startup-progress-dialog flex max-h-[min(78vh,38rem)] w-full max-w-lg flex-col overflow-hidden rounded-xl border shadow-2xl"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="flex min-h-14 items-center gap-3 border-b border-zinc-800 px-4 py-3">
          {mode === "draft" ? (
            <button
              type="button"
              className="grid size-8 shrink-0 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200"
              title="Back"
              aria-label="Back to projects"
              disabled={creatingProject}
              onClick={returnToProjectList}
            >
              <ArrowLeft size={15} aria-hidden="true" />
            </button>
          ) : (
            <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-zinc-900 text-zinc-400">
              <ProjectFolderIcon />
            </span>
          )}
          <div id="project-picker-title" className="min-w-0 flex-1 text-sm font-medium text-zinc-100">
            {mode === "draft" ? "New project" : "Projects"}
          </div>
          <button
            type="button"
            className="grid size-8 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200"
            title="Close"
            aria-label="Close"
            disabled={creatingProject}
            onClick={onCancel}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>

        {mode === "list" ? (
          <>
            <div className="border-b border-zinc-800 p-3">
              <input
                autoFocus
                className="h-9 w-full rounded-lg border border-zinc-800 bg-zinc-950 px-3 text-xs text-zinc-300 outline-none focus:border-sky-500"
                placeholder="Search projects"
                value={query}
                role="combobox"
                aria-autocomplete="list"
                aria-expanded={mode === "list"}
                aria-controls="project-picker-results"
                aria-activedescendant={
                  visibleProjects[activeProjectIndex]
                    ? `project-picker-option-${visibleProjects[activeProjectIndex].id}`
                    : undefined
                }
                onChange={(event) => {
                  setQuery(event.target.value);
                  setActiveProjectIndex(0);
                }}
                onKeyDown={handleProjectSearchKeyDown}
              />
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto p-2">
              <button
                type="button"
                className="mb-1 flex w-full items-center gap-3 rounded-md px-2 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"
                onClick={beginProjectDraft}
              >
                <span className="grid size-8 shrink-0 place-items-center rounded-md bg-zinc-900 text-zinc-400">
                  <Plus size={15} aria-hidden="true" />
                </span>
                <span className="font-medium">New project</span>
              </button>
              <div id="project-picker-results" role="listbox" aria-label="Projects">
              {loading ? (
                <div className="grid place-items-center py-10 text-zinc-500">
                  <LoaderCircle size={18} className="animate-spin" />
                </div>
              ) : loadError ? (
                <div className="px-2 py-8 text-center text-xs text-red-300">{loadError}</div>
              ) : (
                visibleProjects.map((project, index) => {
                  const selected =
                    current?.kind === "existing" && current.projectId === project.id;
                  const active = index === activeProjectIndex;
                  return (
                    <button
                      key={project.id}
                      id={`project-picker-option-${project.id}`}
                      ref={(element) => {
                        projectOptionRefs.current[project.id] = element;
                      }}
                      type="button"
                      className={
                        active
                          ? "flex w-full items-center gap-3 rounded-md bg-sky-500/10 px-2 py-2 text-left text-xs text-sky-100"
                          : selected
                            ? "flex w-full items-center gap-3 rounded-md bg-zinc-800/70 px-2 py-2 text-left text-xs text-sky-100"
                          : "flex w-full items-center gap-3 rounded-md px-2 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"
                      }
                      role="option"
                      aria-selected={active}
                      onMouseEnter={() => setActiveProjectIndex(index)}
                      onClick={() => onSelect(projectContextFromProject(project))}
                    >
                      <span className="grid size-8 shrink-0 place-items-center rounded-md bg-zinc-900 text-zinc-400">
                        <ProjectFolderIcon />
                      </span>
                      <span className="min-w-0 flex-1">
                        <span className="block truncate font-medium">{project.name}</span>
                        <span className="mt-0.5 block truncate text-[10px] text-zinc-500">
                          {project.rootPath || "Managed workspace"}
                        </span>
                      </span>
                      {selected ? <Check size={14} className="shrink-0" aria-hidden="true" /> : null}
                    </button>
                  );
                })
              )}
              {!loading && !loadError && visibleProjects.length === 0 ? (
                <div className="px-2 py-8 text-center text-xs text-zinc-500">
                  No matching projects
                </div>
              ) : null}
              </div>
            </div>
          </>
        ) : (
          <ProjectDraftForm
            draft={draft}
            error={createError}
            saving={creatingProject}
            onCancel={returnToProjectList}
            onChange={setDraft}
            onConfirm={() => void createAndSelectProject()}
          />
        )}
      </div>
    </div>
  );
}

function ProjectDraftForm({
  draft,
  error,
  onCancel,
  onChange,
  onConfirm,
  saving,
}: {
  draft: AddProjectDraft;
  error?: string;
  onCancel: () => void;
  onChange: (draft: AddProjectDraft) => void;
  onConfirm: () => void;
  saving: boolean;
}) {
  const nameInputRef = useRef<HTMLInputElement | null>(null);
  const pathInputRef = useRef<HTMLInputElement | null>(null);
  const [nameEdited, setNameEdited] = useState(Boolean(draft.name));

  useEffect(() => {
    window.requestAnimationFrame(() => pathInputRef.current?.focus());
  }, []);

  function updatePath(path: string, selectGeneratedName = false) {
    const trimmedPath = path.trim();
    onChange({
      name: nameEdited || !trimmedPath ? draft.name : projectNameFromPath(trimmedPath),
      path,
    });
    if (selectGeneratedName && !nameEdited && trimmedPath) {
      window.requestAnimationFrame(() => nameInputRef.current?.select());
    }
  }

  async function chooseDirectory() {
    const selected = await open({
      directory: true,
      multiple: false,
      defaultPath: draft.path.trim() || undefined,
    });
    if (typeof selected === "string") {
      updatePath(selected, true);
    }
  }

  return (
    <form
      className="flex min-h-0 flex-1 flex-col"
      onSubmit={(event) => {
        event.preventDefault();
        if (draft.name.trim() && draft.path.trim() && !saving) {
          onConfirm();
        }
      }}
    >
      <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
        <label className="block space-y-1.5">
          <span className="text-[11px] font-medium text-zinc-400">Project name</span>
          <input
            ref={nameInputRef}
            className="h-9 w-full rounded border border-zinc-700 bg-zinc-950 px-3 text-sm text-zinc-200 outline-none focus:border-sky-500"
            maxLength={120}
            value={draft.name}
            disabled={saving}
            onChange={(event) => {
              setNameEdited(true);
              onChange({ ...draft, name: event.target.value });
            }}
          />
        </label>
        <label className="block space-y-1.5">
          <span className="text-[11px] font-medium text-zinc-400">Project directory</span>
          <div className="flex h-10 items-center rounded border border-zinc-700 bg-zinc-950 focus-within:border-sky-500">
            <input
              ref={pathInputRef}
              className="h-full min-w-0 flex-1 bg-transparent px-3 text-xs text-zinc-200 outline-none placeholder:text-zinc-600"
              placeholder="Paste a directory path"
              value={draft.path}
              disabled={saving}
              spellCheck={false}
              onChange={(event) => updatePath(event.target.value)}
            />
            <button
              type="button"
              className="mr-1 grid size-8 shrink-0 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200 disabled:opacity-40"
              title="Choose directory"
              aria-label="Choose directory"
              disabled={saving}
              onClick={() => void chooseDirectory()}
            >
              <FolderOpen size={14} aria-hidden="true" />
            </button>
          </div>
        </label>
        {error ? (
          <div className="rounded border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-300" role="alert">
            {error}
          </div>
        ) : null}
      </div>
      <div className="flex items-center justify-end gap-2 border-t border-zinc-800 px-4 py-3">
        <button
          type="button"
          className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-40"
          disabled={saving}
          onClick={onCancel}
        >
          Cancel
        </button>
        <button
          type="submit"
          className="inline-flex min-w-16 items-center justify-center gap-1.5 rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-40"
          disabled={!draft.name.trim() || !draft.path.trim() || saving}
        >
          {saving ? <LoaderCircle size={13} className="animate-spin" aria-hidden="true" /> : null}
          Add
        </button>
      </div>
    </form>
  );
}

function AddProjectDialog({
  draft,
  onCancel,
  onChange,
  onConfirm,
  saving,
}: {
  draft: AddProjectDraft;
  onCancel: () => void;
  onChange: (draft: AddProjectDraft) => void;
  onConfirm: () => void;
  saving: boolean;
}) {
  useEffect(() => {
    function closeOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape" && !saving) {
        onCancel();
      }
    }
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [onCancel, saving]);

  return (
    <div
      className="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="add-project-title"
      onMouseDown={() => {
        if (!saving) {
          onCancel();
        }
      }}
    >
      <div
        className="startup-progress-dialog flex max-h-[min(78vh,38rem)] w-full max-w-md flex-col overflow-hidden rounded-lg border shadow-2xl"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="flex min-h-12 items-center gap-3 border-b border-zinc-800 px-4 py-3">
          <FolderPlus size={16} className="shrink-0 text-zinc-400" aria-hidden="true" />
          <div id="add-project-title" className="min-w-0 flex-1 text-sm font-medium text-zinc-100">
            Add project
          </div>
          <button
            type="button"
            className="grid size-8 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200 disabled:opacity-40"
            title="Close"
            aria-label="Close"
            disabled={saving}
            onClick={onCancel}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>
        <ProjectDraftForm
          draft={draft}
          saving={saving}
          onCancel={onCancel}
          onChange={onChange}
          onConfirm={onConfirm}
        />
      </div>
    </div>
  );
}

function ProjectWorkspaceDialog({
  project,
  onCancel,
  onConfirm,
}: {
  project: ProjectSummary;
  onCancel: () => void;
  onConfirm: (workspace: string) => void;
}) {
  const [workspace, setWorkspace] = useState(project.rootPath ?? "");
  const [choosingDirectory, setChoosingDirectory] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    const frame = window.requestAnimationFrame(() => {
      inputRef.current?.focus();
      inputRef.current?.select();
    });
    return () => window.cancelAnimationFrame(frame);
  }, []);

  useEffect(() => {
    function closeOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape" && !choosingDirectory) {
        onCancel();
      }
    }
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [choosingDirectory, onCancel]);

  async function chooseDirectory() {
    setChoosingDirectory(true);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        defaultPath: workspace.trim() || project.rootPath || undefined,
      });
      if (typeof selected === "string") {
        setWorkspace(selected);
        window.requestAnimationFrame(() => {
          inputRef.current?.focus();
          inputRef.current?.select();
        });
      }
    } finally {
      setChoosingDirectory(false);
    }
  }

  return (
    <div
      className="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="project-workspace-title"
      onMouseDown={() => {
        if (!choosingDirectory) {
          onCancel();
        }
      }}
    >
      <div
        className="startup-progress-dialog flex w-full max-w-md flex-col overflow-hidden rounded-lg border shadow-2xl"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="flex min-h-12 items-center gap-3 border-b border-zinc-800 px-4 py-3">
          <ProjectFolderIcon />
          <div id="project-workspace-title" className="min-w-0 flex-1 truncate text-sm font-medium text-zinc-100">
            {project.name}
          </div>
          <button
            type="button"
            className="grid size-8 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200 disabled:opacity-40"
            title="Close"
            aria-label="Close"
            disabled={choosingDirectory}
            onClick={onCancel}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>
        <form
          onSubmit={(event) => {
            event.preventDefault();
            if (!choosingDirectory) {
              onConfirm(workspace);
            }
          }}
        >
          <div className="p-4">
            <label className="block space-y-1.5">
              <span className="text-[11px] font-medium text-zinc-400">Session directory</span>
              <div className="flex h-10 items-center rounded border border-zinc-700 bg-zinc-950">
                <input
                  ref={inputRef}
                  autoFocus
                  className="h-full min-w-0 flex-1 bg-transparent px-3 text-xs text-zinc-200 outline-none placeholder:text-zinc-600"
                  placeholder="Choose or paste a directory"
                  value={workspace}
                  disabled={choosingDirectory}
                  spellCheck={false}
                  onChange={(event) => setWorkspace(event.target.value)}
                />
                <button
                  type="button"
                  className="mr-1 grid size-8 shrink-0 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200 disabled:opacity-40"
                  title="Choose directory"
                  aria-label="Choose directory"
                  disabled={choosingDirectory}
                  onClick={() => void chooseDirectory()}
                >
                  {choosingDirectory ? (
                    <LoaderCircle size={14} className="animate-spin" aria-hidden="true" />
                  ) : (
                    <FolderOpen size={14} aria-hidden="true" />
                  )}
                </button>
              </div>
            </label>
          </div>
          <div className="modal-actions flex items-center justify-end gap-2 border-t border-zinc-800 px-4 py-3">
            <button
              type="button"
              className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-40"
              disabled={choosingDirectory}
              onClick={onCancel}
            >
              Cancel
            </button>
            <button
              type="submit"
              className="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-40"
              disabled={choosingDirectory}
            >
              Add
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}

function SessionReferencePickerDialog({
  excludeSessionIds,
  onCancel,
  onSelect,
}: {
  excludeSessionIds: string[];
  onCancel: () => void;
  onSelect: (session: SessionReferenceRow) => void;
}) {
  const [query, setQuery] = useState("");
  const [offset, setOffset] = useState(0);
  const [page, setPage] = useState<SessionReferencePage | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState("");
  const [activeSessionIndex, setActiveSessionIndex] = useState(0);
  const sessionOptionRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const excludeKey = excludeSessionIds.join("\n");

  useEffect(() => {
    let cancelled = false;
    const timeout = window.setTimeout(
      () => {
        setLoading(true);
        setLoadError("");
        void invoke<SessionReferencePage>("list_session_references", {
          request: {
            query,
            offset,
            limit: 20,
            excludeSessionIds,
          },
        })
          .then((result) => {
            if (!cancelled) {
              setPage(result);
              setActiveSessionIndex(0);
            }
          })
          .catch((caught) => {
            if (!cancelled) {
              setLoadError(errorMessage(caught));
            }
          })
          .finally(() => {
            if (!cancelled) {
              setLoading(false);
            }
          });
      },
      query ? 220 : 0,
    );
    return () => {
      cancelled = true;
      window.clearTimeout(timeout);
    };
  }, [excludeKey, offset, query]);

  useEffect(() => {
    function closeOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        onCancel();
      }
    }
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [onCancel]);

  useEffect(() => {
    const activeSession = page?.items[activeSessionIndex];
    if (activeSession) {
      sessionOptionRefs.current[activeSession.id]?.scrollIntoView({ block: "nearest" });
    }
  }, [activeSessionIndex, page]);

  function handleSessionSearchKeyDown(event: ReactKeyboardEvent<HTMLInputElement>) {
    const items = page?.items ?? [];
    if (event.nativeEvent.isComposing || loading || loadError || items.length === 0) {
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const direction = event.key === "ArrowDown" ? 1 : -1;
      setActiveSessionIndex((current) =>
        movePickerActiveIndex(current, items.length, direction),
      );
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      onSelect(items[Math.min(activeSessionIndex, items.length - 1)]);
    }
  }

  function showSessionPage(nextOffset: number) {
    setPage(null);
    setLoading(true);
    setActiveSessionIndex(0);
    setOffset(Math.max(0, nextOffset));
  }

  return (
    <div
      className="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="session-reference-picker-title"
      onMouseDown={onCancel}
    >
      <div
        className="startup-progress-dialog flex h-[min(78vh,38rem)] w-full max-w-xl flex-col overflow-hidden rounded-xl border shadow-2xl"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="flex items-center gap-3 border-b border-zinc-800 px-4 py-3">
          <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-zinc-900 text-zinc-400">
            <MessageSquare size={16} aria-hidden="true" />
          </span>
          <div className="min-w-0 flex-1">
            <div id="session-reference-picker-title" className="text-sm font-medium text-zinc-100">
              Reference a session
            </div>
            <div className="mt-0.5 text-[11px] text-zinc-500">
              Search previous sessions and add one as historical context.
            </div>
          </div>
          <button
            type="button"
            className="grid size-8 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200"
            title="Close"
            aria-label="Close"
            onClick={onCancel}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>

        <div className="border-b border-zinc-800 p-3">
          <input
            autoFocus
            className="h-9 w-full rounded-lg border border-zinc-800 bg-zinc-950 px-3 text-xs text-zinc-300 outline-none focus:border-sky-500"
            placeholder="Search title, workspace, or session ID"
            value={query}
            role="combobox"
            aria-autocomplete="list"
            aria-expanded={!loading && !loadError}
            aria-controls="session-reference-results"
            aria-activedescendant={
              page?.items[activeSessionIndex]
                ? `session-reference-option-${page.items[activeSessionIndex].id}`
                : undefined
            }
            onChange={(event) => {
              setQuery(event.target.value);
              setOffset(0);
              setPage(null);
              setLoading(true);
              setActiveSessionIndex(0);
            }}
            onKeyDown={handleSessionSearchKeyDown}
          />
        </div>

        <div
          id="session-reference-results"
          className="min-h-0 flex-1 overflow-y-auto p-2"
          role="listbox"
          aria-label="Sessions"
        >
          {loading ? (
            <EmptyState text="Loading sessions..." />
          ) : loadError ? (
            <EmptyState text={loadError} />
          ) : page?.items.length ? (
            <div className="space-y-1">
              {page.items.map((session, index) => (
                <button
                  key={session.id}
                  id={`session-reference-option-${session.id}`}
                  ref={(element) => {
                    sessionOptionRefs.current[session.id] = element;
                  }}
                  type="button"
                  className={
                    index === activeSessionIndex
                      ? "flex w-full items-center gap-3 rounded-lg bg-sky-500/10 px-3 py-2.5 text-left text-sky-100"
                      : "flex w-full items-center gap-3 rounded-lg px-3 py-2.5 text-left hover:bg-zinc-800"
                  }
                  role="option"
                  aria-selected={index === activeSessionIndex}
                  onMouseEnter={() => setActiveSessionIndex(index)}
                  onClick={() => onSelect(session)}
                >
                  <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-zinc-900 text-zinc-400">
                    <MessageSquare size={14} aria-hidden="true" />
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-xs font-medium text-zinc-200">
                      {session.title || session.id}
                    </span>
                    <span className="mt-0.5 block truncate text-[10px] text-zinc-500">
                      {session.workspace || session.id}
                    </span>
                  </span>
                  <span className="shrink-0 text-[10px] text-zinc-500">
                    {formatDateTime(session.updatedAt)}
                  </span>
                </button>
              ))}
            </div>
          ) : (
            <EmptyState text={query ? "No matching sessions" : "No sessions available"} />
          )}
        </div>

        <div className="flex items-center gap-2 border-t border-zinc-800 px-4 py-3">
          <span className="text-[11px] text-zinc-500">
            Page {Math.floor(offset / 20) + 1}
          </span>
          <div className="min-w-0 flex-1" />
          <button
            type="button"
            className="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
            title="Previous page"
            aria-label="Previous page"
            disabled={loading || offset === 0}
            onClick={() => showSessionPage(offset - 20)}
          >
            <ArrowLeft size={14} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
            title="Next page"
            aria-label="Next page"
            disabled={loading || !page?.hasMore}
            onClick={() => showSessionPage(offset + 20)}
          >
            <ChevronRight size={14} aria-hidden="true" />
          </button>
        </div>
      </div>
    </div>
  );
}

function FileReferencePickerDialog({
  initialPath,
  mode,
  onCancel,
  onSelect,
}: {
  initialPath: string;
  mode: "file" | "directory";
  onCancel: () => void;
  onSelect: (paths: string[]) => void;
}) {
  const [path, setPath] = useState<string | null>(initialPath.trim() || null);
  const [offset, setOffset] = useState(0);
  const [page, setPage] = useState<ReferenceDirectoryPage | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState("");
  const [refreshKey, setRefreshKey] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setLoadError("");
    void invoke<ReferenceDirectoryPage>("list_reference_directory", {
      request: { path, offset, limit: 100 },
    })
      .then((result) => {
        if (!cancelled) {
          setPage(result);
        }
      })
      .catch((caught) => {
        if (!cancelled) {
          setLoadError(errorMessage(caught));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [offset, path, refreshKey]);

  useEffect(() => {
    function closeOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        onCancel();
      }
    }
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [onCancel]);

  function navigate(nextPath: string | null) {
    setPath(nextPath);
    setOffset(0);
    setPage(null);
  }

  function toggle(pathToToggle: string) {
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(pathToToggle)) {
        next.delete(pathToToggle);
      } else {
        next.add(pathToToggle);
      }
      return next;
    });
  }

  return (
    <div
      className="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="file-reference-picker-title"
      onMouseDown={onCancel}
    >
      <div
        className="startup-progress-dialog flex h-[min(82vh,42rem)] w-full max-w-2xl flex-col overflow-hidden rounded-xl border shadow-2xl"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="flex items-center gap-3 border-b border-zinc-800 px-4 py-3">
          <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-zinc-900 text-zinc-400">
            {mode === "directory" ? (
              <FolderOpen size={16} aria-hidden="true" />
            ) : (
              <File size={16} aria-hidden="true" />
            )}
          </span>
          <div className="min-w-0 flex-1">
            <div id="file-reference-picker-title" className="text-sm font-medium text-zinc-100">
              {mode === "directory" ? "Reference directories" : "Reference files"}
            </div>
            <div className="mt-0.5 text-[11px] text-zinc-500">
              Browse locally without opening the system file picker.
            </div>
          </div>
          <button
            type="button"
            className="grid size-8 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200"
            title="Close"
            aria-label="Close"
            onClick={onCancel}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>

        <div className="flex items-center gap-2 border-b border-zinc-800 px-3 py-2">
          <button
            type="button"
            className="rounded px-2 py-1 text-xs text-zinc-400 hover:bg-zinc-800 hover:text-zinc-200"
            onClick={() => navigate(null)}
          >
            Roots
          </button>
          <button
            type="button"
            className="grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
            title="Parent directory"
            aria-label="Parent directory"
            disabled={!page?.parentPath}
            onClick={() => navigate(page?.parentPath ?? null)}
          >
            <ArrowLeft size={14} aria-hidden="true" />
          </button>
          <div
            className="min-w-0 flex-1 truncate rounded bg-zinc-950/60 px-2 py-1.5 font-mono text-[11px] text-zinc-400"
            title={page?.currentPath || "Computer roots"}
          >
            {page?.currentPath || "Computer roots"}
          </div>
          <button
            type="button"
            className="grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800"
            title="Refresh"
            aria-label="Refresh"
            onClick={() => setRefreshKey((current) => current + 1)}
          >
            <RefreshCw size={13} aria-hidden="true" />
          </button>
          {mode === "directory" && page?.currentPath ? (
            <button
              type="button"
              className="rounded border border-zinc-700 px-2 py-1 text-[11px] text-zinc-300 hover:bg-zinc-800"
              onClick={() => toggle(page.currentPath)}
            >
              {selected.has(page.currentPath) ? "Unselect current" : "Select current"}
            </button>
          ) : null}
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto p-2">
          {loading ? (
            <EmptyState text="Loading directory..." />
          ) : loadError ? (
            <div className="space-y-3 p-3">
              <EmptyState text={loadError} />
              <div className="flex justify-center">
                <button
                  type="button"
                  className="rounded border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-800"
                  onClick={() => navigate(null)}
                >
                  Browse roots
                </button>
              </div>
            </div>
          ) : page?.entries.length ? (
            <div className="space-y-0.5">
              {page.entries.map((entry) => {
                const selectable = entry.kind === mode;
                const checked = selected.has(entry.path);
                return (
                  <div
                    key={entry.path}
                    className="flex min-h-10 items-center gap-2 rounded-lg px-2 hover:bg-zinc-800"
                  >
                    <input
                      type="checkbox"
                      className="size-4 shrink-0 accent-sky-500"
                      checked={checked}
                      disabled={!selectable}
                      aria-label={`Select ${entry.name}`}
                      onChange={() => toggle(entry.path)}
                    />
                    <button
                      type="button"
                      className={
                        entry.kind === "directory"
                          ? "flex min-w-0 flex-1 items-center gap-2 py-2 text-left text-xs text-zinc-200"
                          : selectable
                            ? "flex min-w-0 flex-1 items-center gap-2 py-2 text-left text-xs text-zinc-300"
                            : "flex min-w-0 flex-1 items-center gap-2 py-2 text-left text-xs text-zinc-600"
                      }
                      onClick={() => {
                        if (entry.kind === "directory") {
                          navigate(entry.path);
                        } else if (selectable) {
                          toggle(entry.path);
                        }
                      }}
                    >
                      {entry.kind === "directory" ? (
                        <FolderOpen size={14} className="shrink-0 text-sky-400" aria-hidden="true" />
                      ) : (
                        <File size={14} className="shrink-0 text-zinc-500" aria-hidden="true" />
                      )}
                      <span className="min-w-0 flex-1 truncate">{entry.name}</span>
                      {entry.size != null ? (
                        <span className="shrink-0 text-[10px] text-zinc-500">
                          {formatFileSize(entry.size)}
                        </span>
                      ) : null}
                    </button>
                  </div>
                );
              })}
            </div>
          ) : (
            <EmptyState text="This directory is empty" />
          )}
        </div>

        <div className="flex items-center gap-2 border-t border-zinc-800 px-4 py-3">
          <button
            type="button"
            className="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
            title="Previous page"
            aria-label="Previous page"
            disabled={loading || offset === 0}
            onClick={() => setOffset((current) => Math.max(0, current - 100))}
          >
            <ArrowLeft size={14} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-400 hover:bg-zinc-800 disabled:opacity-35"
            title="Next page"
            aria-label="Next page"
            disabled={loading || !page?.hasMore}
            onClick={() => setOffset((current) => current + 100)}
          >
            <ChevronRight size={14} aria-hidden="true" />
          </button>
          <span className="text-[11px] text-zinc-500">{selected.size} selected</span>
          <div className="min-w-0 flex-1" />
          <button
            type="button"
            className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800"
            onClick={onCancel}
          >
            Cancel
          </button>
          <button
            type="button"
            className="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-40"
            disabled={selected.size === 0}
            onClick={() => onSelect(Array.from(selected))}
          >
            Add selected
          </button>
        </div>
      </div>
    </div>
  );
}

function ComposerReferenceTray({
  showProjectPicker,
  project,
  references,
  openProjectPicker,
  removeProject,
  removeReference,
}: {
  showProjectPicker: boolean;
  project: ProjectContext | null;
  references: ComposerReference[];
  openProjectPicker: () => void;
  removeProject: () => void;
  removeReference: (id: string) => void;
}) {
  if (!showProjectPicker && references.length === 0) {
    return null;
  }
  return (
    <div className="attachment-tray" aria-label="Context references">
      {showProjectPicker ? (
        <div
          className={`attachment-pill project-context-pill${project ? "" : " is-placeholder"}`}
          title={project?.path ?? project?.label ?? "Select a project"}
        >
          <button
            type="button"
            className="project-context-trigger"
            aria-label={project ? `Change project ${project.label}` : "Select project"}
            onClick={openProjectPicker}
          >
            <ProjectFolderIcon expanded={Boolean(project)} />
            <span>{project?.label ?? "Select project"}</span>
          </button>
          {project ? (
            <button
              type="button"
              title="Clear project selection"
              aria-label={`Clear project ${project.label}`}
              onClick={removeProject}
            >
              <X size={12} aria-hidden="true" />
            </button>
          ) : null}
        </div>
      ) : null}
      {references.map((reference) => (
        <div
          key={reference.id}
          className="attachment-pill"
          title={reference.sessionId || reference.path || reference.label}
        >
          {reference.kind === "session" ? (
            <MessageSquare size={13} aria-hidden="true" />
          ) : reference.kind === "directory" ? (
            <FolderOpen size={13} aria-hidden="true" />
          ) : (
            <File size={13} aria-hidden="true" />
          )}
          <span>{reference.label}</span>
          <button
            type="button"
            title="Remove reference"
            aria-label={`Remove ${reference.label}`}
            onClick={() => removeReference(reference.id)}
          >
            <X size={12} aria-hidden="true" />
          </button>
        </div>
      ))}
    </div>
  );
}

function AttachmentTray({
  attachments,
  removeAttachment,
}: {
  attachments: ComposerAttachment[];
  removeAttachment: (id: string) => void;
}) {
  if (attachments.length === 0) {
    return null;
  }

  return (
    <div className="attachment-tray">
      {attachments.map((attachment) => (
        <div
          key={attachment.id}
          className={attachment.previewUrl ? "attachment-pill has-preview" : "attachment-pill"}
          title={attachment.path || attachment.label}
        >
          {attachment.previewUrl ? (
            <img src={attachment.previewUrl} alt="" className="attachment-preview" />
          ) : attachment.kind === "image" ? (
            <Image size={13} aria-hidden="true" />
          ) : (
            <File size={13} aria-hidden="true" />
          )}
          <span>{attachment.label}</span>
          <button
            type="button"
            title="Remove attachment"
            aria-label={`Remove ${attachment.label}`}
            onClick={() => removeAttachment(attachment.id)}
          >
            <X size={12} aria-hidden="true" />
          </button>
        </div>
      ))}
    </div>
  );
}

function ComposerModelSelect({
  models,
  providers,
  saveModelAdditionalParams,
  session,
  saving,
  setDefaultModel,
}: {
  models: ModelSettings[];
  providers: ProviderSettings[];
  saveModelAdditionalParams: (
    model: ModelSettings,
    params: Record<string, unknown>,
  ) => Promise<void>;
  session: SessionSummary | null;
  saving: boolean;
  setDefaultModel: (id: string) => Promise<void>;
}) {
  const [openMenu, setOpenMenu] = useState(false);
  const defaultModel = models.find((model) => model.isDefault) ?? null;
  const [sessionModelId, setSessionModelId] = useState<string | null>(
    session?.currentModelId ?? null,
  );
  const [sessionAdditionalParams, setSessionAdditionalParams] = useState<Record<string, unknown>>(
    session?.modelAdditionalParams ?? {},
  );
  const [sessionSaving, setSessionSaving] = useState(false);
  const [sessionError, setSessionError] = useState<string | null>(null);
  const sessionSettingsVersionRef = useRef(0);
  const selectedModelId = session
    ? sessionModelId ?? defaultModel?.id ?? null
    : defaultModel?.id ?? null;
  const selectedModel = models.find((model) => model.id === selectedModelId) ?? defaultModel;
  const groupedModels = useMemo(() => {
    const grouped = new Map<string, ModelSettings[]>();
    for (const model of models) {
      const rows = grouped.get(model.providerId) ?? [];
      rows.push(model);
      grouped.set(model.providerId, rows);
    }
    return grouped;
  }, [models]);
  const providerRows = useMemo(() => {
    const providersWithModels = providers.filter((provider) => groupedModels.has(provider.id));
    if (models.length > 0 && providersWithModels.length === 0) {
      return [{ id: "", name: "Models", iconDataUrl: null, baseUrl: "", key: "", hasKey: false }];
    }
    return providersWithModels;
  }, [groupedModels, models.length, providers]);
  const initialProviderId =
    selectedModel?.providerId || providerRows[0]?.id || "";
  const [activeProviderId, setActiveProviderId] = useState(initialProviderId);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const hasParameterControls = useMemo(
    () =>
      Boolean(
        selectedModel && additionalParamsFields(selectedModel.additionalParamsSchema).length > 0,
      ),
    [selectedModel],
  );

  useEffect(() => {
    if (!session) {
      setSessionModelId(null);
      setSessionAdditionalParams({});
      setSessionError(null);
      return;
    }
    setSessionModelId(session.currentModelId ?? null);
    setSessionAdditionalParams(session.modelAdditionalParams ?? {});
    setSessionError(null);
  }, [session?.id, session?.currentModelId, session?.modelAdditionalParams]);

  useEffect(() => {
    if (openMenu) {
      setActiveProviderId(selectedModel?.providerId || providerRows[0]?.id || "");
    }
  }, [openMenu, selectedModel?.providerId, providerRows]);

  useEffect(() => {
    if (!openMenu) {
      return;
    }
    function closeMenu(event: MouseEvent) {
      if (!menuRef.current?.contains(event.target as Node)) {
        setOpenMenu(false);
      }
    }
    window.addEventListener("mousedown", closeMenu);
    return () => window.removeEventListener("mousedown", closeMenu);
  }, [openMenu]);

  useEffect(() => {
    if (!openMenu || !session) {
      return;
    }
    const version = ++sessionSettingsVersionRef.current;
    let cancelled = false;
    void invoke<SessionModelSettings>("get_session_model_settings", {
      request: { sessionId: session.id },
    })
      .then((settings) => {
        if (!cancelled && sessionSettingsVersionRef.current === version) {
          setSessionModelId(settings.modelId ?? null);
          setSessionAdditionalParams(settings.modelAdditionalParams);
        }
      })
      .catch((caught) => {
        if (!cancelled && sessionSettingsVersionRef.current === version) {
          setSessionError(errorMessage(caught));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [openMenu, session?.id]);

  const activeModels =
    activeProviderId === ""
      ? models
      : groupedModels.get(activeProviderId) ?? [];
  const parameterValue = session
    ? sessionAdditionalParams
    : selectedModel?.defaultAdditionalParams ?? {};
  const isSaving = saving || sessionSaving;

  async function selectModel(model: ModelSettings) {
    setSessionError(null);
    if (!session) {
      await setDefaultModel(model.id);
      return;
    }

    setSessionSaving(true);
    const version = ++sessionSettingsVersionRef.current;
    try {
      const settings = await invoke<SessionModelSettings>("save_session_model_settings", {
        request: {
          sessionId: session.id,
          modelId: model.id,
          modelAdditionalParams: {},
        },
      });
      if (sessionSettingsVersionRef.current === version) {
        setSessionModelId(settings.modelId ?? model.id);
        setSessionAdditionalParams(settings.modelAdditionalParams);
      }
    } catch (caught) {
      setSessionError(errorMessage(caught));
    } finally {
      setSessionSaving(false);
    }
  }

  async function saveAdditionalParams(params: Record<string, unknown>) {
    if (!selectedModel) {
      return;
    }
    setSessionError(null);
    if (!session) {
      await saveModelAdditionalParams(selectedModel, params);
      return;
    }

    setSessionSaving(true);
    const version = ++sessionSettingsVersionRef.current;
    try {
      const settings = await invoke<SessionModelSettings>("save_session_model_settings", {
        request: {
          sessionId: session.id,
          modelId: selectedModel.id,
          modelAdditionalParams: params,
        },
      });
      if (sessionSettingsVersionRef.current === version) {
        setSessionModelId(settings.modelId ?? selectedModel.id);
        setSessionAdditionalParams(settings.modelAdditionalParams);
      }
    } catch (caught) {
      setSessionError(errorMessage(caught));
    } finally {
      setSessionSaving(false);
    }
  }

  return (
    <div ref={menuRef} className="relative min-w-0 max-w-[11rem]">
      <button
        type="button"
        className="composer-model-trigger flex h-7 max-w-full items-center gap-1 rounded border border-zinc-700 px-2 text-xs text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100 disabled:opacity-60"
        disabled={isSaving || models.length === 0}
        title={session ? "Session model" : "Default model"}
        aria-expanded={openMenu}
        aria-haspopup="menu"
        onClick={() => setOpenMenu((value) => !value)}
      >
        <span className="min-w-0 truncate">
          {selectedModel ? selectedModel.name || selectedModel.apiModel : "No models"}
        </span>
        <ChevronDown size={13} className="shrink-0" aria-hidden="true" />
      </button>
      {openMenu ? (
        <div className="floating-menu-surface composer-model-menu absolute bottom-9 right-0 z-20 grid overflow-hidden rounded border border-zinc-700 bg-zinc-950 shadow-xl">
          <div className="composer-model-providers min-h-0 overflow-auto border-r border-zinc-800 py-1">
            {providerRows.map((provider) => {
              const active = provider.id === activeProviderId;
              const count =
                provider.id === "" ? models.length : groupedModels.get(provider.id)?.length ?? 0;
              return (
                <button
                  key={provider.id || "all-models"}
                  type="button"
                  className={
                    active
                      ? "flex w-full items-center gap-2 bg-zinc-800 px-2 py-2 text-left text-xs text-zinc-100"
                      : "flex w-full items-center gap-2 px-2 py-2 text-left text-xs text-zinc-400 hover:bg-zinc-900 hover:text-zinc-100"
                  }
                  onMouseEnter={() => setActiveProviderId(provider.id)}
                  onClick={() => setActiveProviderId(provider.id)}
                >
                  <span className="min-w-0 flex-1 truncate">{provider.name || provider.baseUrl}</span>
                  <span className="shrink-0 text-[10px] text-zinc-500">{count}</span>
                </button>
              );
            })}
          </div>
          <div className={`composer-model-options flex min-h-0 flex-col ${selectedModel && hasParameterControls ? "has-parameters" : ""}`}>
            <div className="composer-model-list min-h-0 flex-1 overflow-auto py-1">
              {activeModels.length === 0 ? (
                <div className="px-3 py-4 text-center text-xs text-zinc-500">No models</div>
              ) : (
                activeModels.map((model) => {
                  const selected = selectedModel?.id === model.id;
                  return (
                    <button
                      key={model.id}
                      type="button"
                      disabled={isSaving}
                      className={
                        selected
                          ? "flex w-full items-center gap-2 bg-sky-500/10 px-3 py-2 text-left text-xs text-sky-100 disabled:opacity-60"
                          : "flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-900 hover:text-zinc-100 disabled:opacity-60"
                      }
                      onClick={() => void selectModel(model)}
                    >
                      <span className="min-w-0 flex-1 truncate">{model.name || model.apiModel}</span>
                      {selected ? (
                        <span className="shrink-0 rounded border border-sky-500/40 px-1 py-0.5 text-[10px] text-sky-200">
                          {session ? "Current" : "Default"}
                        </span>
                      ) : null}
                    </button>
                  );
                })
              )}
            </div>
            {selectedModel && hasParameterControls ? (
              <div className="composer-model-parameters min-h-0 overflow-auto px-3 py-2">
                <AdditionalParamsEditor
                  schema={selectedModel.additionalParamsSchema}
                  value={parameterValue}
                  onChange={(params) => void saveAdditionalParams(params)}
                />
              </div>
            ) : null}
            {sessionError ? (
              <div className="border-t border-rose-500/30 px-3 py-2 text-[11px] text-rose-300">
                {sessionError}
              </div>
            ) : null}
          </div>
        </div>
      ) : null}
    </div>
  );
}

async function constrainWindowPosition(
  position: WindowPoint,
  size: { width: number; height: number },
  anchor: WindowPoint,
): Promise<WindowPoint> {
  const monitor = await monitorFromPoint(anchor.x, anchor.y);
  if (!monitor) {
    return {
      x: Math.round(position.x),
      y: Math.round(position.y),
    };
  }

  const left = monitor.workArea.position.x + WINDOW_EDGE_MARGIN;
  const top = monitor.workArea.position.y + WINDOW_EDGE_MARGIN;
  const right =
    monitor.workArea.position.x + monitor.workArea.size.width - size.width - WINDOW_EDGE_MARGIN;
  const bottom =
    monitor.workArea.position.y + monitor.workArea.size.height - size.height - WINDOW_EDGE_MARGIN;

  return {
    x: Math.round(clamp(position.x, left, Math.max(left, right))),
    y: Math.round(clamp(position.y, top, Math.max(top, bottom))),
  };
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

async function fallbackBubblePosition(anchor?: WindowPoint): Promise<WindowPoint> {
  const [position, size, scaleFactor] = await Promise.all([
    appWindow.outerPosition(),
    appWindow.outerSize(),
    appWindow.scaleFactor(),
  ]);
  const anchorX = anchor == null ? null : anchor.x * scaleFactor;
  const anchorY = anchor == null ? null : anchor.y * scaleFactor;
  const rawPosition = {
    x:
      anchorX == null
        ? position.x + size.width - BUBBLE_SIZE - 12
        : position.x + anchorX - BUBBLE_SIZE / 2,
    y: anchorY == null ? position.y + 48 : position.y + anchorY - BUBBLE_SIZE / 2,
  };
  return constrainWindowPosition(
    rawPosition,
    { width: BUBBLE_SIZE, height: BUBBLE_SIZE },
    {
      x: rawPosition.x + BUBBLE_SIZE / 2,
      y: rawPosition.y + BUBBLE_SIZE / 2,
    },
  );
}

async function captureWindowBounds(window: Window): Promise<WindowBounds> {
  const [position, size] = await Promise.all([window.outerPosition(), window.outerSize()]);
  return {
    x: position.x,
    y: position.y,
    width: size.width,
    height: size.height,
  };
}

async function captureWindowPosition(window: Window): Promise<WindowPoint> {
  const position = await window.outerPosition();
  return {
    x: position.x,
    y: position.y,
  };
}

function BubbleView({
  hasRunningSession,
  restore,
}: {
  hasRunningSession: boolean;
  restore: () => void;
}) {
  const dragStartRef = useRef<{ x: number; y: number } | null>(null);

  return (
    <main
      className="grid h-screen w-screen place-items-center overflow-hidden bg-transparent"
      data-bubble="true"
      onContextMenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        void invoke("popup_bubble_menu", {
          x: event.clientX,
          y: event.clientY,
        });
      }}
      onMouseDown={(event) => {
        if (event.button === 0 && event.detail === 1) {
          dragStartRef.current = { x: event.screenX, y: event.screenY };
          void appWindow.startDragging();
        }
      }}
      onDoubleClick={(event) => {
        event.stopPropagation();
        restore();
      }}
    >
      <button
        type="button"
        className="relative grid size-[68px] place-items-center rounded-full border border-zinc-700 bg-zinc-950/95 p-0 hover:border-sky-500/60 hover:bg-zinc-900/95"
        title="Restore Dolores"
        aria-label="Restore Dolores"
        onDoubleClick={(event) => event.stopPropagation()}
        onClick={(event) => {
          event.stopPropagation();
          const dragStart = dragStartRef.current;
          dragStartRef.current = null;
          if (
            dragStart &&
            Math.hypot(event.screenX - dragStart.x, event.screenY - dragStart.y) > 4
          ) {
            return;
          }
          restore();
        }}
      >
        <img className="size-8 rounded-lg" src={appIcon} alt="" draggable={false} />
        <span
          className={
            hasRunningSession
              ? "absolute bottom-2 right-2 size-3 rounded-full border border-zinc-950 bg-emerald-400"
              : "absolute bottom-2 right-2 size-3 rounded-full border border-zinc-950 bg-zinc-500"
          }
        />
      </button>
    </main>
  );
}

function WindowResizeHandles() {
  return (
    <div aria-hidden="true">
      {WINDOW_RESIZE_HANDLES.map(({ direction, className }) => (
        <div
          key={direction}
          className={`fixed z-[100] ${className}`}
          onMouseDown={(event) => {
            if (event.button !== 0) {
              return;
            }
            event.preventDefault();
            event.stopPropagation();
            void appWindow.startResizeDragging(direction);
          }}
        />
      ))}
    </div>
  );
}

function WindowTitleBar({
  enterBubbleMode,
  goHome,
  isHome,
  openSettings,
  sessionWindow,
  setTheme,
  theme,
}: {
  enterBubbleMode: (anchor?: WindowPoint) => void;
  goHome: () => void;
  isHome: boolean;
  openSettings: () => void;
  sessionWindow: boolean;
  setTheme: (theme: AppTheme) => void;
  theme: AppTheme;
}) {
  const [themeMenuOpen, setThemeMenuOpen] = useState(false);
  const themeMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!themeMenuOpen) {
      return;
    }
    function closeThemeMenu(event: MouseEvent) {
      if (!themeMenuRef.current?.contains(event.target as Node)) {
        setThemeMenuOpen(false);
      }
    }
    function closeThemeMenuOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        setThemeMenuOpen(false);
      }
    }
    window.addEventListener("mousedown", closeThemeMenu);
    window.addEventListener("keydown", closeThemeMenuOnEscape);
    return () => {
      window.removeEventListener("mousedown", closeThemeMenu);
      window.removeEventListener("keydown", closeThemeMenuOnEscape);
    };
  }, [themeMenuOpen]);

  return (
    <div
      className="sidecar-titlebar grid h-8 shrink-0 grid-cols-[auto_1fr_auto] items-center border-b border-zinc-800 bg-zinc-950 text-zinc-300"
      onDoubleClick={() => void appWindow.toggleMaximize()}
      onMouseDown={(event) => {
        if (event.button === 0 && event.detail === 1) {
          void appWindow.startDragging();
        }
      }}
    >
      <div className="flex items-center gap-2 pl-2">
        <img
          className="size-4 rounded-sm"
          src={appIcon}
          alt=""
          draggable={false}
          aria-hidden="true"
        />
      </div>
      <div />
      <div className="flex h-full justify-end">
        {!sessionWindow && !isHome ? (
          <button
            type="button"
            className="grid h-full w-9 place-items-center text-sm text-zinc-300 hover:bg-zinc-800 hover:text-white"
            title="Home"
            aria-label="Home"
            onMouseDown={(event) => event.stopPropagation()}
            onDoubleClick={(event) => event.stopPropagation()}
            onClick={goHome}
          >
            <Home size={14} aria-hidden="true" />
          </button>
        ) : null}
        <div ref={themeMenuRef} className="relative h-full">
          <button
            type="button"
            className="grid h-full w-9 place-items-center text-sm text-zinc-300 hover:bg-zinc-800 hover:text-white"
            title="Choose theme"
            aria-label="Choose theme"
            aria-haspopup="menu"
            aria-expanded={themeMenuOpen}
            onMouseDown={(event) => event.stopPropagation()}
            onDoubleClick={(event) => event.stopPropagation()}
            onClick={() => setThemeMenuOpen((current) => !current)}
          >
            <Shirt size={14} aria-hidden="true" />
          </button>
          {themeMenuOpen ? (
            <div
              className="absolute right-0 top-full z-50 w-36 overflow-hidden rounded-b border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
              role="menu"
              aria-label="Theme"
              onMouseDown={(event) => event.stopPropagation()}
              onDoubleClick={(event) => event.stopPropagation()}
            >
              <ThemeMenuItem
                active={theme === "light"}
                icon={<Sun size={14} aria-hidden="true" />}
                label="Light"
                onSelect={() => {
                  setTheme("light");
                  setThemeMenuOpen(false);
                }}
              />
              <ThemeMenuItem
                active={theme === "dark"}
                icon={<Moon size={14} aria-hidden="true" />}
                label="Dark"
                onSelect={() => {
                  setTheme("dark");
                  setThemeMenuOpen(false);
                }}
              />
              <ThemeMenuItem
                active={theme === "glass"}
                icon={<Sparkles size={14} aria-hidden="true" />}
                label="Dark Glass"
                onSelect={() => {
                  setTheme("glass");
                  setThemeMenuOpen(false);
                }}
              />
              <ThemeMenuItem
                active={theme === "light-glass"}
                icon={<Sparkles size={14} aria-hidden="true" />}
                label="Light Glass"
                onSelect={() => {
                  setTheme("light-glass");
                  setThemeMenuOpen(false);
                }}
              />
            </div>
          ) : null}
        </div>
        {!sessionWindow ? (
          <button
            type="button"
            className="grid h-full w-9 place-items-center text-sm text-zinc-300 hover:bg-zinc-800 hover:text-white"
            title="Settings"
            aria-label="Settings"
            onMouseDown={(event) => event.stopPropagation()}
            onDoubleClick={(event) => event.stopPropagation()}
            onClick={openSettings}
          >
            <Settings size={14} aria-hidden="true" />
          </button>
        ) : null}
        {!sessionWindow ? (
          <WindowButton
            label="Collapse to bubble"
            onClick={(event) => {
              const rect = event.currentTarget.getBoundingClientRect();
              enterBubbleMode({
                x: rect.left + rect.width / 2,
                y: rect.top + rect.height / 2,
              });
            }}
          >
            <Minus size={14} aria-hidden="true" />
          </WindowButton>
        ) : null}
        <WindowButton label="Maximize" onClick={() => void appWindow.toggleMaximize()}>
          <Square size={13} aria-hidden="true" />
        </WindowButton>
        <WindowButton
          label="Close"
          danger
          onClick={() => void appWindow.close()}
        >
          <X size={15} aria-hidden="true" />
        </WindowButton>
      </div>
    </div>
  );
}

function ThemeMenuItem({
  active,
  icon,
  label,
  onSelect,
}: {
  active: boolean;
  icon: ReactNode;
  label: string;
  onSelect: () => void;
}) {
  return (
    <button
      type="button"
      className={
        active
          ? "flex w-full items-center gap-2 bg-sky-500/10 px-3 py-2 text-left text-xs text-sky-100"
          : "flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"
      }
      role="menuitemradio"
      aria-checked={active}
      onClick={onSelect}
    >
      <span className="grid size-4 shrink-0 place-items-center">{icon}</span>
      <span className="min-w-0 flex-1">{label}</span>
      {active ? <Check size={13} aria-hidden="true" /> : null}
    </button>
  );
}

function SessionActionsMenu({
  onOpenManagement,
}: {
  onOpenManagement: () => void;
}) {
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const managementItemRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    if (!menuOpen) {
      return;
    }
    function closeMenu(event: MouseEvent) {
      if (!menuRef.current?.contains(event.target as Node)) {
        setMenuOpen(false);
      }
    }
    function closeMenuOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        setMenuOpen(false);
        window.requestAnimationFrame(() => triggerRef.current?.focus());
      }
    }
    window.addEventListener("mousedown", closeMenu);
    window.addEventListener("keydown", closeMenuOnEscape);
    return () => {
      window.removeEventListener("mousedown", closeMenu);
      window.removeEventListener("keydown", closeMenuOnEscape);
    };
  }, [menuOpen]);

  useEffect(() => {
    if (menuOpen) {
      managementItemRef.current?.focus();
    }
  }, [menuOpen]);

  return (
    <div ref={menuRef} className="relative flex h-7 shrink-0 max-[239px]:hidden">
      <button
        ref={triggerRef}
        type="button"
        className="grid w-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 hover:text-zinc-100"
        title="Session actions"
        aria-label="Session actions"
        aria-haspopup="menu"
        aria-expanded={menuOpen}
        onClick={() => setMenuOpen((current) => !current)}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown") {
            event.preventDefault();
            setMenuOpen(true);
          }
        }}
      >
        <List size={15} aria-hidden="true" />
      </button>
      {menuOpen ? (
        <div
          className="floating-menu-surface absolute right-0 top-full z-50 mt-1 w-48 overflow-hidden rounded border border-zinc-700 py-1 shadow-xl"
          role="menu"
          aria-label="Session actions"
        >
          <div className="px-3 py-1 text-[10px] text-zinc-500" role="presentation">
            Session
          </div>
          <button
            ref={managementItemRef}
            type="button"
            className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
            role="menuitem"
            onClick={() => {
              setMenuOpen(false);
              onOpenManagement();
            }}
          >
            <SlidersHorizontal size={14} aria-hidden="true" />
            <span>Session management</span>
          </button>
        </div>
      ) : null}
    </div>
  );
}

function WorkspaceOpenButton({
  onOpen,
  openers,
}: {
  onOpen: (openerId: string) => void;
  openers: WorkspaceOpenersSettings;
}) {
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const enabledOpeners = openers.items.filter((item) => item.enabled);
  const defaultOpener =
    enabledOpeners.find((item) => item.id === openers.defaultId) ?? enabledOpeners[0];

  useEffect(() => {
    if (!menuOpen) {
      return;
    }
    function closeMenu(event: MouseEvent) {
      if (!menuRef.current?.contains(event.target as Node)) {
        setMenuOpen(false);
      }
    }
    function closeMenuOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        setMenuOpen(false);
      }
    }
    window.addEventListener("mousedown", closeMenu);
    window.addEventListener("keydown", closeMenuOnEscape);
    return () => {
      window.removeEventListener("mousedown", closeMenu);
      window.removeEventListener("keydown", closeMenuOnEscape);
    };
  }, [menuOpen]);

  if (!defaultOpener) {
    return null;
  }

  return (
    <div ref={menuRef} className="relative flex h-7 shrink-0">
      <button
        type="button"
        className="grid w-7 place-items-center rounded-l border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
        title={`Open workspace with ${defaultOpener.label}`}
        aria-label={`Open workspace with ${defaultOpener.label}`}
        onClick={() => onOpen(defaultOpener.id)}
      >
        <WorkspaceOpenerIcon icon={defaultOpener.icon} size={14} />
      </button>
      <button
        type="button"
        className="grid w-5 place-items-center rounded-r border border-l-0 border-zinc-700 text-zinc-400 hover:bg-zinc-800 hover:text-zinc-200"
        title="Choose how to open workspace"
        aria-label="Choose how to open workspace"
        aria-haspopup="menu"
        aria-expanded={menuOpen}
        onClick={() => setMenuOpen((current) => !current)}
      >
        <ChevronDown size={11} aria-hidden="true" />
      </button>
      {menuOpen ? (
        <div
          className="absolute right-0 top-full z-50 mt-1 max-h-72 w-44 overflow-y-auto rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
          role="menu"
          aria-label="Open workspace with"
        >
          {enabledOpeners.map((opener) => (
            <button
              key={opener.id}
              type="button"
              className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"
              role="menuitem"
              onClick={() => {
                setMenuOpen(false);
                onOpen(opener.id);
              }}
            >
              <span className="grid size-4 shrink-0 place-items-center">
                <WorkspaceOpenerIcon icon={opener.icon} size={14} />
              </span>
              <span className="min-w-0 flex-1 truncate">{opener.label}</span>
              {opener.id === defaultOpener.id ? (
                <Check size={13} className="text-sky-300" aria-hidden="true" />
              ) : null}
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}

function WorkspaceOpenerIcon({ icon, size }: { icon: string; size: number }) {
  const customIcons = useWorkspaceIconCatalog();
  const customIcon = customIcons.find((entry) => entry.value === icon);
  if (customIcon) {
    return (
      <img
        src={customIcon.dataUrl}
        className="workspace-opener-custom-icon"
        style={{ width: size, height: size }}
        alt=""
        aria-hidden="true"
      />
    );
  }
  const props = { size, "aria-hidden": true } as const;
  switch (icon) {
    case "terminal":
    case "linux":
      return <Terminal {...props} />;
    case "code":
      return <Code2 {...props} />;
    case "folder":
      return <FolderOpen {...props} />;
    default:
      return <Square {...props} />;
  }
}

function WindowButton({
  children,
  danger = false,
  label,
  onClick,
}: {
  children: ReactNode;
  danger?: boolean;
  label: string;
  onClick: (event: ReactMouseEvent<HTMLButtonElement>) => void;
}) {
  return (
    <button
      type="button"
      className={
        danger
          ? "grid h-full w-10 place-items-center text-sm text-zinc-300 hover:bg-rose-600 hover:text-white"
          : "grid h-full w-10 place-items-center text-sm text-zinc-300 hover:bg-zinc-800 hover:text-white"
      }
      aria-label={label}
      title={label}
      onMouseDown={(event) => event.stopPropagation()}
      onDoubleClick={(event) => event.stopPropagation()}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function UsageIndicator({ usage }: { usage: UsageMetrics | null }) {
  const percent = usage ? usagePercent(usage) : null;
  const tone =
    usage == null || percent == null
      ? "neutral"
      : percent >= 85
        ? "danger"
        : percent >= 60
          ? "warn"
          : "ok";
  const label = usage == null
    ? "Usage unavailable"
    : percent == null
      ? "Token usage"
      : `${Math.round(percent)}% context used`;
  const showDetails = usage != null;
  const detailsId = showDetails ? "context-usage-details" : undefined;
  return (
    <div className="usage-indicator-shell">
      <div
        className={`usage-indicator usage-indicator-${tone}`}
        title={!showDetails ? label : undefined}
        aria-describedby={detailsId}
        aria-label={label}
        role="img"
        tabIndex={showDetails ? 0 : undefined}
        style={{ "--usage-percent": `${Math.min(Math.max(percent ?? 0, 0), 100)}%` } as CSSProperties}
      >
        <span />
      </div>
      {showDetails ? (
        <div id={detailsId} className="usage-details" role="tooltip">
          {usageDetailRows(usage).map(([rowLabel, value], index) => (
            <div
              key={rowLabel}
              className={`usage-details-row${index === 0 ? " usage-details-row-primary" : ""}`}
            >
              <span>{rowLabel}:</span>
              <span>{value}</span>
            </div>
          ))}
        </div>
      ) : null}
    </div>
  );
}

function ErrorToast({ message, onClose }: { message: string; onClose: () => void }) {
  return (
    <div className="error-toast fixed left-2 right-2 top-10 z-50 rounded border shadow-lg backdrop-blur">
      <div className="grid grid-cols-[minmax(0,1fr)_auto] gap-2 p-2">
        <div className="error-toast-message max-h-32 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
          {message}
        </div>
        <button
          type="button"
          className="error-toast-close grid size-6 place-items-center rounded"
          title="Close"
          aria-label="Close error"
          onClick={onClose}
        >
          <X size={14} aria-hidden="true" />
        </button>
      </div>
    </div>
  );
}

function StartupProgressDialog({ progress }: { progress: StartupProgress }) {
  const sessionReady = progress.phase !== "creating";
  const mcpConnecting = progress.phase === "connecting";
  const mcpFetchingTools = progress.phase === "fetching_tools";
  const mcpConnected = progress.phase === "connected" || progress.phase === "fetched_tools";
  const mcpFailed = progress.phase === "error";
  const serverSuffix = progress.serverName ? `: ${progress.serverName}` : "";
  const title = progress.phase === "creating"
    ? "Preparing session"
    : mcpConnecting
      ? `Connecting MCP service${serverSuffix}`
      : mcpFetchingTools
        ? `Discovering MCP tools${serverSuffix}`
        : mcpConnected
        ? "Starting agent"
        : "Starting with limited MCP access";

  return (
    <div
      className="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center px-5"
      role="dialog"
      aria-modal="true"
      aria-labelledby="startup-progress-title"
    >
      <div className="startup-progress-dialog w-full max-w-sm rounded-xl border p-4 shadow-2xl backdrop-blur">
        <div className="flex items-center gap-3">
          <div className="startup-progress-spinner grid size-9 shrink-0 place-items-center rounded-full">
            <LoaderCircle size={19} className="animate-spin" aria-hidden="true" />
          </div>
          <div className="min-w-0">
            <div id="startup-progress-title" className="text-sm font-medium">
              {title}
            </div>
            <div className="mt-0.5 text-xs text-zinc-400">
              Please wait while Dolores prepares this run.
            </div>
          </div>
        </div>

        <div className="mt-4 space-y-2 text-xs">
          <StartupProgressStep
            active={!sessionReady}
            complete={sessionReady}
            label="Create or restore session"
          />
          <StartupProgressStep
            active={mcpConnecting || mcpFetchingTools}
            complete={mcpConnected}
            error={mcpFailed}
            label={mcpFailed
              ? `MCP service unavailable${serverSuffix}`
              : mcpFetchingTools
                ? `Discover tools${serverSuffix}`
                : `Connect MCP services${serverSuffix}`}
          />
          <StartupProgressStep
            active={mcpConnected || mcpFailed}
            complete={false}
            label={mcpFailed ? "Continue starting agent" : "Start agent"}
          />
        </div>

        {progress.error ? (
          <div className="startup-progress-error mt-3 max-h-24 overflow-auto whitespace-pre-wrap break-words rounded border px-2.5 py-2 text-xs leading-5">
            {progress.error}
          </div>
        ) : null}
      </div>
    </div>
  );
}

function StartupProgressStep({
  active,
  complete,
  error = false,
  label,
}: {
  active: boolean;
  complete: boolean;
  error?: boolean;
  label: string;
}) {
  const marker = error ? (
    <CircleAlert size={14} aria-hidden="true" />
  ) : complete ? (
    <CheckCircle2 size={14} aria-hidden="true" />
  ) : active ? (
    <LoaderCircle size={14} className="animate-spin" aria-hidden="true" />
  ) : (
    <Circle size={14} aria-hidden="true" />
  );
  const tone = error
    ? "startup-progress-step-error"
    : complete
      ? "startup-progress-step-complete"
      : active
        ? "startup-progress-step-active"
        : "startup-progress-step-pending";

  return (
    <div className={`startup-progress-step ${tone} flex items-center gap-2`}>
      <span className="grid size-5 shrink-0 place-items-center">{marker}</span>
      <span>{label}</span>
    </div>
  );
}

function SettingsView({
  activeTab,
  deleteMcpServer,
  installMcpServer,
  deleteModel,
  deleteProvider,
  deleteRule,
  overview,
  loading,
  saveConfigSettings,
  saveCoreConfig,
  saveDesktopSettings,
  saveModel,
  saveMcpServer,
  saveProvider,
  saveRule,
  saving,
  setDefaultModel,
  setMcpServerEnabled,
}: {
  activeTab: SettingsTab;
  deleteMcpServer: (server: McpServerSettings) => void;
  installMcpServer: () => Promise<boolean>;
  deleteModel: (id: string) => Promise<boolean>;
  deleteProvider: (id: string) => Promise<boolean>;
  deleteRule: (id: number) => void;
  overview: SettingsOverview | null;
  loading: boolean;
  saveConfigSettings: (request: SaveConfigSettingsRequest) => void;
  saveCoreConfig: (request: SaveCoreConfigRequest) => Promise<void>;
  saveDesktopSettings: (request: SaveDesktopSettingsRequest) => Promise<void>;
  saveModel: (request: SaveModelRequest) => Promise<boolean>;
  saveMcpServer: (request: SaveMcpServerRequest) => void;
  saveProvider: (request: SaveProviderRequest) => Promise<boolean>;
  saveRule: (request: { id: number; rule: string }) => void;
  saving: boolean;
  setDefaultModel: (id: string) => void;
  setMcpServerEnabled: (server: McpServerSettings, enabled: boolean) => void;
}) {
  const settingsPageRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    settingsPageRef.current?.scrollTo({ top: 0 });
  }, [activeTab]);

  if (loading && !overview) {
    return (
      <section className="min-h-0 flex-1 overflow-auto px-2 py-2">
        <EmptyState text="Loading settings..." />
      </section>
    );
  }

  if (!overview) {
    return (
      <section className="min-h-0 flex-1 overflow-auto px-2 py-2">
        <EmptyState text="Settings unavailable" />
      </section>
    );
  }

  return (
    <section
      ref={settingsPageRef}
      className="settings-page min-h-0 flex-1 overflow-auto px-3 py-4"
    >
      <SettingsTabPanel active={activeTab === "desktop"} tab="desktop">
        <DesktopSettingsEditor
          overview={overview}
          saveDesktopSettings={saveDesktopSettings}
        />
      </SettingsTabPanel>

      <SettingsTabPanel active={activeTab === "agents"} tab="agents">
        <section className="agent-settings-group">
          <h2 className="agent-settings-title">Model for Agent</h2>
          <div className="settings-panel agent-settings-panel">
            <CoreConfigEditor
              config={overview.coreConfig}
              models={overview.models}
              saveCoreConfig={saveCoreConfig}
            />
          </div>
        </section>
      </SettingsTabPanel>

      <SettingsTabPanel active={activeTab === "models"} tab="models">
        <section className="model-settings-section">
          <h2 className="sr-only">Models</h2>
          <ModelSettingsEditor
            deleteModel={deleteModel}
            deleteProvider={deleteProvider}
            models={overview.models}
            providerTemplates={overview.providerTemplates}
            providers={overview.providers}
            saveModel={saveModel}
            saveProvider={saveProvider}
            saving={saving}
            setDefaultModel={setDefaultModel}
          />
        </section>
      </SettingsTabPanel>

      <SettingsTabPanel active={activeTab === "mcp"} tab="mcp">
        <SettingsSection title="MCP">
          <McpSettingsEditor
            deleteMcpServer={deleteMcpServer}
            installMcpServer={installMcpServer}
            mcpServers={overview.mcpServers}
            saveMcpServer={saveMcpServer}
            saving={saving}
            setMcpServerEnabled={setMcpServerEnabled}
          />
        </SettingsSection>
      </SettingsTabPanel>

      <SettingsTabPanel active={activeTab === "rules"} tab="rules">
        <SettingsSection
          title="Agent rules"
          subtitle={`${overview.rules.length} custom rules`}
        >
          <RuleEditor
            rules={overview.rules}
            saving={saving}
            saveRule={saveRule}
            deleteRule={deleteRule}
          />
        </SettingsSection>
      </SettingsTabPanel>
    </section>
  );
}

function SettingsTabs({
  activeTab,
  onChange,
}: {
  activeTab: SettingsTab;
  onChange: (tab: SettingsTab) => void;
}) {
  const [moreOpen, setMoreOpen] = useState(false);
  const [visibleCount, setVisibleCount] = useState(SETTINGS_TABS.length);
  const tabsRef = useRef<HTMLElement | null>(null);
  const moreRef = useRef<HTMLDivElement | null>(null);
  const measureListRef = useRef<HTMLDivElement | null>(null);
  const tabMeasureRefs = useRef<Array<HTMLSpanElement | null>>([]);
  const moreMeasureRef = useRef<HTMLSpanElement | null>(null);
  const visibleTabs = SETTINGS_TABS.slice(0, visibleCount);
  const overflowTabs = SETTINGS_TABS.slice(visibleCount);
  const activeTabOverflowed = overflowTabs.some((tab) => tab.id === activeTab);

  useLayoutEffect(() => {
    const tabs = tabsRef.current;
    const measureList = measureListRef.current;
    if (!tabs || !measureList) {
      return;
    }
    const tabsElement = tabs;
    const measureListElement = measureList;

    function updateOverflow() {
      const tabWidths = SETTINGS_TABS.map(
        (_tab, index) => tabMeasureRefs.current[index]?.getBoundingClientRect().width ?? 0,
      );
      const moreWidth = moreMeasureRef.current?.getBoundingClientRect().width ?? 0;
      const styles = window.getComputedStyle(measureListElement);
      const gap = Number.parseFloat(styles.columnGap || styles.gap) || 0;
      const nextVisibleCount = visibleSettingsTabCount(
        tabWidths,
        moreWidth,
        tabsElement.clientWidth,
        gap,
      );
      setVisibleCount((current) => current === nextVisibleCount ? current : nextVisibleCount);
      if (nextVisibleCount === SETTINGS_TABS.length) {
        setMoreOpen(false);
      }
    }

    updateOverflow();
    const observer = new ResizeObserver(updateOverflow);
    observer.observe(tabsElement);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    if (!moreOpen) {
      return;
    }
    function closeMore(event: MouseEvent) {
      if (!moreRef.current?.contains(event.target as Node)) {
        setMoreOpen(false);
      }
    }
    function closeMoreOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        setMoreOpen(false);
      }
    }
    window.addEventListener("mousedown", closeMore);
    window.addEventListener("keydown", closeMoreOnEscape);
    return () => {
      window.removeEventListener("mousedown", closeMore);
      window.removeEventListener("keydown", closeMoreOnEscape);
    };
  }, [moreOpen]);

  function selectTab(tab: SettingsTab) {
    onChange(tab);
    setMoreOpen(false);
  }

  return (
    <nav ref={tabsRef} className="settings-tabs" aria-label="Settings sections">
      <div className="settings-tab-list" role="tablist">
        {visibleTabs.map((tab) => (
          <button
            key={tab.id}
            id={`settings-tab-${tab.id}`}
            type="button"
            role="tab"
            className={`settings-tab ${activeTab === tab.id ? "settings-tab-active" : ""}`}
            aria-controls={`settings-panel-${tab.id}`}
            aria-selected={activeTab === tab.id}
            onClick={() => selectTab(tab.id)}
          >
            {tab.label}
          </button>
        ))}
        {overflowTabs.length > 0 ? (
          <div ref={moreRef} className="settings-more">
            <button
              type="button"
              className={`settings-tab settings-more-trigger ${activeTabOverflowed ? "settings-tab-active" : ""}`}
              aria-expanded={moreOpen}
              aria-haspopup="menu"
              onClick={() => setMoreOpen((open) => !open)}
            >
              <span>More</span>
              <ChevronDown size={12} aria-hidden="true" />
            </button>
            {moreOpen ? (
              <div className="settings-more-menu" role="menu">
                {overflowTabs.map((tab) => (
                  <button
                    key={tab.id}
                    type="button"
                    className="settings-more-item"
                    role="menuitemradio"
                    aria-checked={activeTab === tab.id}
                    aria-controls={`settings-panel-${tab.id}`}
                    onClick={() => selectTab(tab.id)}
                  >
                    <span>{tab.label}</span>
                    {activeTab === tab.id ? <Check size={13} aria-hidden="true" /> : null}
                  </button>
                ))}
              </div>
            ) : null}
          </div>
        ) : null}
        <div ref={measureListRef} className="settings-tab-measurements" aria-hidden="true">
          {SETTINGS_TABS.map((tab, index) => (
            <span
              key={tab.id}
              ref={(element) => {
                tabMeasureRefs.current[index] = element;
              }}
              className="settings-tab settings-tab-measure"
            >
              {tab.label}
            </span>
          ))}
          <span ref={moreMeasureRef} className="settings-tab settings-tab-measure">
            <span>More</span>
            <ChevronDown size={12} aria-hidden="true" />
          </span>
        </div>
      </div>
    </nav>
  );
}

function SettingsTabPanel({
  active,
  children,
  tab,
}: {
  active: boolean;
  children: ReactNode;
  tab: SettingsTab;
}) {
  return (
    <div
      id={`settings-panel-${tab}`}
      role="tabpanel"
      aria-label={SETTINGS_TABS.find((item) => item.id === tab)?.label}
      hidden={!active}
    >
      {children}
    </div>
  );
}

function useAutoSavingSettings<T>(
  savedValue: T,
  save: (value: T) => Promise<void>,
  debounceMs: number,
): [T, (update: T | ((current: T) => T)) => void] {
  const [draft, setDraftState] = useState(savedValue);
  const draftRef = useRef(savedValue);
  const confirmedRef = useRef(savedValue);
  const saveRef = useRef(save);
  const queuedRef = useRef<T | null>(null);
  const saveInFlightRef = useRef(false);
  const savedKey = JSON.stringify(savedValue);
  const draftKey = JSON.stringify(draft);

  useEffect(() => {
    saveRef.current = save;
  }, [save]);

  const drainQueue = useCallback(async () => {
    if (saveInFlightRef.current) {
      return;
    }
    saveInFlightRef.current = true;
    try {
      while (queuedRef.current != null) {
        const next = queuedRef.current;
        queuedRef.current = null;
        await saveRef.current(next);
      }
    } finally {
      saveInFlightRef.current = false;
    }
  }, []);

  const queueSave = useCallback(
    (value: T) => {
      if (JSON.stringify(value) === JSON.stringify(confirmedRef.current)) {
        return;
      }
      queuedRef.current = value;
      void drainQueue();
    },
    [drainQueue],
  );

  const setDraft = useCallback((update: T | ((current: T) => T)) => {
    setDraftState((current) => {
      const next = typeof update === "function"
        ? (update as (current: T) => T)(current)
        : update;
      draftRef.current = next;
      return next;
    });
  }, []);

  useEffect(() => {
    const previousConfirmed = confirmedRef.current;
    confirmedRef.current = savedValue;
    if (JSON.stringify(draftRef.current) === JSON.stringify(previousConfirmed)) {
      draftRef.current = savedValue;
      setDraftState(savedValue);
    }
  }, [savedKey]);

  useEffect(() => {
    if (draftKey === JSON.stringify(confirmedRef.current)) {
      return;
    }
    const timeout = window.setTimeout(() => queueSave(draftRef.current), debounceMs);
    return () => window.clearTimeout(timeout);
  }, [debounceMs, draftKey, queueSave]);

  return [draft, setDraft];
}

function CoreConfigEditor({
  config,
  models,
  saveCoreConfig,
}: {
  config: CoreConfigSettings;
  models: ModelSettings[];
  saveCoreConfig: (request: SaveCoreConfigRequest) => Promise<void>;
}) {
  const [draft, setDraft] = useAutoSavingSettings(config, saveCoreConfig, 0);

  function updateModel(
    key: keyof CoreConfigSettings,
    value: string,
  ) {
    setDraft((current) => ({ ...current, [key]: value }));
  }

  return (
    <div className="settings-list agent-settings-list">
      <CoreConfigModelSelect
        description="Used for newly-created main sessions without an explicit model."
        label="Main agent"
        models={models}
        value={draft.mainModelId}
        onChange={(value) => updateModel("mainModelId", value)}
      />
      <CoreConfigModelSelect
        description="Used when Dolores creates a context recovery agent."
        label="Recovery agent"
        models={models}
        value={draft.recoveryModelId}
        onChange={(value) => updateModel("recoveryModelId", value)}
      />
      <CoreConfigModelSelect
        description="Used for child agents spawned from a main session."
        label="Subagent"
        models={models}
        value={draft.subagentModelId}
        onChange={(value) => updateModel("subagentModelId", value)}
      />
    </div>
  );
}

function CoreConfigModelSelect({
  description,
  label,
  models,
  onChange,
  value,
}: {
  description: string;
  label: string;
  models: ModelSettings[];
  onChange: (value: string) => void;
  value: string;
}) {
  const configuredModelMissing = Boolean(value) && !models.some((model) => model.id === value);

  return (
    <label className="settings-preference-row agent-model-preference">
      <div className="settings-preference-copy">
        <div className="settings-preference-title">{label}</div>
        <div className="settings-preference-description">{description}</div>
      </div>
      <select
        className="settings-preference-control h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
        value={value}
        onChange={(event) => onChange(event.target.value)}
      >
        <option value="">Use main model</option>
        {configuredModelMissing ? (
          <option value={value}>{value} · unavailable</option>
        ) : null}
        {models.map((model) => (
          <option key={model.id} value={model.id}>
            {model.providerName
              ? `${model.providerName} · ${model.name || model.apiModel}`
              : model.name || model.apiModel}
          </option>
        ))}
      </select>
    </label>
  );
}

function ModelSettingsEditor({
  deleteModel,
  deleteProvider,
  models,
  providerTemplates,
  providers,
  saveModel,
  saveProvider,
  saving,
  setDefaultModel,
}: {
  deleteModel: (id: string) => Promise<boolean>;
  deleteProvider: (id: string) => Promise<boolean>;
  models: ModelSettings[];
  providerTemplates: ProviderTemplate[];
  providers: ProviderSettings[];
  saveModel: (request: SaveModelRequest) => Promise<boolean>;
  saveProvider: (request: SaveProviderRequest) => Promise<boolean>;
  saving: boolean;
  setDefaultModel: (id: string) => void;
}) {
  const [expandedProviderIds, setExpandedProviderIds] = useState<Set<string>>(
    () => new Set(),
  );
  const [dialog, setDialog] = useState<ModelManagementDialog | null>(null);
  const modelsByProvider = useMemo(() => {
    const grouped = new Map<string, ModelSettings[]>();
    for (const model of models) {
      const rows = grouped.get(model.providerId) ?? [];
      rows.push(model);
      grouped.set(model.providerId, rows);
    }
    return grouped;
  }, [models]);
  const dialogProviderId = dialog && "providerId" in dialog ? dialog.providerId : null;
  const dialogModelId = dialog && "modelId" in dialog ? dialog.modelId : null;
  const activeProvider = dialogProviderId
    ? providers.find((provider) => provider.id === dialogProviderId) ?? null
    : null;
  const activeModel = dialogModelId
    ? models.find((model) => model.id === dialogModelId) ?? null
    : null;

  useEffect(() => {
    if (dialogProviderId && !activeProvider) {
      setDialog(null);
    } else if (dialogModelId && !activeModel) {
      setDialog(null);
    }
  }, [activeModel, activeProvider, dialogModelId, dialogProviderId]);

  function toggleProvider(providerId: string) {
    setExpandedProviderIds((current) => {
      const next = new Set(current);
      if (next.has(providerId)) {
        next.delete(providerId);
      } else {
        next.add(providerId);
      }
      return next;
    });
  }

  function expandProvider(providerId: string) {
    setExpandedProviderIds((current) => {
      if (current.has(providerId)) {
        return current;
      }
      const next = new Set(current);
      next.add(providerId);
      return next;
    });
  }

  return (
    <div className="model-management">
      <div className="model-management-header">
        <h3 className="model-management-title">Model Management</h3>
        <div className="model-management-actions">
          <button
            type="button"
            className="model-management-add-button"
            disabled={saving}
            title="Add provider"
            aria-label="Add provider"
            onClick={() => setDialog({ kind: "new-provider" })}
          >
            <span>Add provider</span>
            <Plus size={14} aria-hidden="true" />
          </button>
        </div>
      </div>
      {dialog?.kind === "new-provider" ? (
        <ProviderDialog
          providerTemplates={providerTemplates}
          saving={saving}
          onCancel={() => setDialog(null)}
          onSave={async (request) => {
            if (await saveProvider(request)) {
              setDialog(null);
            }
          }}
        />
      ) : null}
      {dialog?.kind === "edit-provider" && activeProvider ? (
        <ProviderDialog
          provider={activeProvider}
          providerTemplates={providerTemplates}
          saving={saving}
          onCancel={() => setDialog(null)}
          onSave={async (request) => {
            if (await saveProvider(request)) {
              setDialog(null);
            }
          }}
        />
      ) : null}
      {dialog?.kind === "new-model" ? (
        <ModelDialog
          defaultProviderId={dialog.providerId}
          providers={providers}
          providerTemplates={providerTemplates}
          saving={saving}
          onCancel={() => setDialog(null)}
          onSave={async (request) => {
            if (await saveModel(request)) {
              expandProvider(request.providerId);
              setDialog(null);
            }
          }}
        />
      ) : null}
      {dialog?.kind === "edit-model" && activeModel ? (
        <ModelDialog
          model={activeModel}
          providers={providers}
          providerTemplates={providerTemplates}
          saving={saving}
          onCancel={() => setDialog(null)}
          onSave={async (request) => {
            if (await saveModel(request)) {
              expandProvider(request.providerId);
              setDialog(null);
            }
          }}
        />
      ) : null}
      {dialog?.kind === "delete-provider" && activeProvider ? (
        <SettingsDeleteDialog
          description={`Delete ${activeProvider.name || activeProvider.baseUrl} and its ${
            modelsByProvider.get(activeProvider.id)?.length ?? 0
          } configured models?`}
          label="Delete provider"
          saving={saving}
          onCancel={() => setDialog(null)}
          onConfirm={async () => {
            if (await deleteProvider(activeProvider.id)) {
              setDialog(null);
            }
          }}
        />
      ) : null}
      {dialog?.kind === "delete-model" && activeModel ? (
        <SettingsDeleteDialog
          description={`Delete ${activeModel.name || activeModel.apiModel} from ${
            activeModel.providerName || "this provider"
          }?`}
          label="Delete model"
          saving={saving}
          onCancel={() => setDialog(null)}
          onConfirm={async () => {
            if (await deleteModel(activeModel.id)) {
              setDialog(null);
            }
          }}
        />
      ) : null}
      {providers.length === 0 ? (
        <div className="model-provider-empty">
          <SettingsMuted text="No providers configured" />
        </div>
      ) : (
        <div className="model-provider-list">
          {providers.map((provider) => {
            const providerModels = modelsByProvider.get(provider.id) ?? [];
            const expanded = expandedProviderIds.has(provider.id);
            return (
              <div
                key={provider.id}
                className={`model-provider-group ${expanded ? "is-expanded" : ""}`}
              >
                <ProviderListItem
                  expanded={expanded}
                  modelCount={providerModels.length}
                  onAddModel={() =>
                    setDialog({ kind: "new-model", providerId: provider.id })
                  }
                  onDelete={() =>
                    setDialog({ kind: "delete-provider", providerId: provider.id })
                  }
                  onEdit={() =>
                    setDialog({ kind: "edit-provider", providerId: provider.id })
                  }
                  onToggle={() => toggleProvider(provider.id)}
                  provider={provider}
                  saving={saving}
                />
                {expanded ? (
                  <div className="model-provider-models">
                    {providerModels.length === 0 ? (
                      <button
                        type="button"
                        className="model-provider-models-empty"
                        disabled={saving}
                        onClick={() =>
                          setDialog({ kind: "new-model", providerId: provider.id })
                        }
                      >
                        No models. Add one
                      </button>
                    ) : (
                      providerModels.map((model) => (
                        <ProviderModelListItem
                          key={model.id}
                          model={model}
                          saving={saving}
                          onDelete={() =>
                            setDialog({ kind: "delete-model", modelId: model.id })
                          }
                          onEdit={() =>
                            setDialog({ kind: "edit-model", modelId: model.id })
                          }
                          onSetDefault={() => setDefaultModel(model.id)}
                        />
                      ))
                    )}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

type ModelManagementDialog =
  | { kind: "new-provider" }
  | { kind: "edit-provider"; providerId: string }
  | { kind: "delete-provider"; providerId: string }
  | { kind: "new-model"; providerId: string }
  | { kind: "edit-model"; modelId: string }
  | { kind: "delete-model"; modelId: string };

function SettingsDeleteDialog({
  description,
  label,
  onCancel,
  onConfirm,
  saving,
}: {
  description: string;
  label: string;
  onCancel: () => void;
  onConfirm: () => void;
  saving: boolean;
}) {
  return (
    <SettingsEditorDialog
      ariaLabel={label}
      icon={<Trash2 size={16} aria-hidden="true" />}
      onCancel={onCancel}
      saving={saving}
      subtitle="This action cannot be undone."
      title={label}
    >
      <SettingsDeleteConfirmation
        description={description}
        label={label}
        saving={saving}
        onCancel={onCancel}
        onConfirm={onConfirm}
      />
    </SettingsEditorDialog>
  );
}

function SettingsDeleteConfirmation({
  description,
  label,
  onCancel,
  onConfirm,
  saving,
}: {
  description: string;
  label: string;
  onCancel: () => void;
  onConfirm: () => void;
  saving: boolean;
}) {
  return (
    <div className="flex min-h-64 flex-col justify-between gap-6 px-4 py-5">
      <div className="flex gap-3 rounded border border-rose-500/30 bg-rose-500/10 p-3">
        <CircleAlert size={18} className="mt-0.5 shrink-0 text-rose-300" aria-hidden="true" />
        <div>
          <div className="text-sm font-medium text-rose-100">Confirm deletion</div>
          <div className="mt-1 text-xs leading-5 text-rose-200/80">{description}</div>
        </div>
      </div>
      <div className="flex justify-end gap-2">
        <button
          type="button"
          disabled={saving}
          className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
          onClick={onCancel}
        >
          Cancel
        </button>
        <button
          type="button"
          disabled={saving}
          className="rounded bg-rose-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-rose-400 disabled:opacity-50"
          onClick={onConfirm}
        >
          {saving ? "Deleting..." : label}
        </button>
      </div>
    </div>
  );
}

function SettingsCheckbox({
  checked,
  disabled = false,
  hideLabel = false,
  label,
  onChange,
}: {
  checked: boolean;
  disabled?: boolean;
  hideLabel?: boolean;
  label: string;
  onChange: (checked: boolean) => void;
}) {
  return (
    <label
      className={`settings-checkbox inline-flex select-none items-center gap-2 text-xs text-zinc-300 ${disabled ? "cursor-not-allowed opacity-50" : "cursor-pointer"}`}
    >
      <input
        type="checkbox"
        className="settings-checkbox-input sr-only"
        checked={checked}
        disabled={disabled}
        onChange={(event) => onChange(event.target.checked)}
      />
      <span className="settings-checkbox-control grid size-4 shrink-0 place-items-center rounded-[4px] border" aria-hidden="true">
        {checked ? <Check size={12} strokeWidth={3} /> : null}
      </span>
      <span className={hideLabel ? "sr-only" : undefined}>{label}</span>
    </label>
  );
}

function McpSettingsEditor({
  deleteMcpServer,
  installMcpServer,
  mcpServers,
  saveMcpServer,
  saving,
  setMcpServerEnabled,
}: {
  deleteMcpServer: (server: McpServerSettings) => void;
  installMcpServer: () => Promise<boolean>;
  mcpServers: McpServerSettings[];
  saveMcpServer: (request: SaveMcpServerRequest) => void;
  saving: boolean;
  setMcpServerEnabled: (server: McpServerSettings, enabled: boolean) => void;
}) {
  const [activeTab, setActiveTab] = useState<"installed" | "catalog">("installed");
  const [draft, setDraft] = useState<McpServerSettings | "new" | null>(null);
  const [nodeDialogOpen, setNodeDialogOpen] = useState(false);

  async function installPackage() {
    if (await installMcpServer()) {
      setActiveTab("installed");
    }
  }

  return (
    <div className="space-y-3">
      <div className="flex min-h-8 items-center gap-2">
        <div className="mcp-catalog-tabs" role="tablist" aria-label="MCP server catalog">
          <button
            type="button"
            id="mcp-installed-tab"
            role="tab"
            aria-selected={activeTab === "installed"}
            aria-controls="mcp-installed-panel"
            tabIndex={activeTab === "installed" ? 0 : -1}
            className={`mcp-catalog-tab ${activeTab === "installed" ? "is-active" : ""}`}
            onClick={() => setActiveTab("installed")}
          >
            Installed ({mcpServers.length})
          </button>
          <button
            type="button"
            id="mcp-catalog-tab"
            role="tab"
            aria-selected={activeTab === "catalog"}
            aria-controls="mcp-catalog-panel"
            tabIndex={activeTab === "catalog" ? 0 : -1}
            className={`mcp-catalog-tab ${activeTab === "catalog" ? "is-active" : ""}`}
            onClick={() => setActiveTab("catalog")}
          >
            Catalog
          </button>
        </div>
        {activeTab === "installed" ? (
          <div className="ml-auto flex items-center gap-2">
            <IconButton label="Manage Node.js runtime" onClick={() => setNodeDialogOpen(true)}>
              <Terminal size={14} aria-hidden="true" />
            </IconButton>
            <IconButton
              disabled={saving}
              label="Install MCP server package"
              onClick={() => void installPackage()}
            >
              <PackageOpen size={14} aria-hidden="true" />
            </IconButton>
            <IconButton label="Add server" onClick={() => setDraft("new")}>
              <Plus size={14} aria-hidden="true" />
            </IconButton>
          </div>
        ) : null}
      </div>
      {nodeDialogOpen ? (
        <NodeRuntimeDialog onCancel={() => setNodeDialogOpen(false)} />
      ) : null}
      {draft === "new" ? (
        <McpServerDialog
          saving={saving}
          onCancel={() => setDraft(null)}
          onSave={(request) => {
            saveMcpServer(request);
            setDraft(null);
          }}
        />
      ) : draft ? (
        <McpServerDialog
          server={draft}
          saving={saving}
          onCancel={() => setDraft(null)}
          onDelete={() => {
            if (window.confirm(`Delete MCP server "${draft.name}"?`)) {
              deleteMcpServer(draft);
              setDraft(null);
            }
          }}
          onSave={(request) => {
            saveMcpServer(request);
            setDraft(null);
          }}
        />
      ) : null}
      {activeTab === "installed" && mcpServers.length === 0 ? (
        <div
          id="mcp-installed-panel"
          role="tabpanel"
          aria-labelledby="mcp-installed-tab"
        >
          <SettingsMuted text="No MCP servers installed" />
        </div>
      ) : activeTab === "installed" ? (
        <div
          id="mcp-installed-panel"
          role="tabpanel"
          aria-labelledby="mcp-installed-tab"
          className="space-y-2"
        >
          {mcpServers.map((server) => (
            <McpServerCard
              key={server.id}
              onEdit={setDraft}
              saving={saving}
              server={server}
              setMcpServerEnabled={setMcpServerEnabled}
            />
          ))}
        </div>
      ) : (
        <div
          role="tabpanel"
          id="mcp-catalog-panel"
          aria-labelledby="mcp-catalog-tab"
          className="mcp-catalog-empty rounded border px-4 py-5"
        >
          <div className="flex items-start gap-3">
            <span className="mcp-catalog-package-icon grid size-8 shrink-0 place-items-center rounded border border-zinc-800 text-sky-300">
              <PackageOpen size={16} aria-hidden="true" />
            </span>
            <div className="min-w-0 flex-1">
              <div className="text-xs font-medium text-zinc-200">No catalog packages available</div>
            </div>
            <button
              type="button"
              disabled={saving}
              className="mcp-catalog-install-button shrink-0 rounded border border-sky-500/40 px-2.5 py-1.5 text-xs text-sky-200 hover:bg-sky-500/10 disabled:opacity-50"
              onClick={() => void installPackage()}
            >
              Install package
            </button>
          </div>
        </div>
      )}
      {activeTab === "installed" ? (
        <div className="text-[11px] leading-5 text-zinc-500">
          Enabled servers are loaded when a session runtime starts. Restart an existing runtime after changing this setting.
        </div>
      ) : null}
    </div>
  );
}

function NodeRuntimeDialog({ onCancel }: { onCancel: () => void }) {
  const [runtime, setRuntime] = useState<NodeRuntime | null>(null);
  const [loading, setLoading] = useState(true);
  const [installing, setInstalling] = useState(false);
  const [progressEvents, setProgressEvents] = useState<NodeInstallProgressNotification[]>([]);
  const [error, setError] = useState<string | null>(null);
  const requestSequence = useRef(0);
  const activeRequestIdRef = useRef<number | null>(null);

  async function detectRuntime() {
    setLoading(true);
    setError(null);
    try {
      setRuntime(await invoke<NodeRuntime | null>("detect_node_runtime"));
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void detectRuntime();
    let disposed = false;
    const unlisten = listen<NodeInstallProgressNotification>(
      "sidecar://node-install-progress",
      (event) => {
        if (disposed || event.payload.requestId !== activeRequestIdRef.current) {
          return;
        }
        setProgressEvents((current) => {
          const previous = current[current.length - 1];
          if (previous?.stage === "downloading" && event.payload.stage === "downloading") {
            return [...current.slice(0, -1), event.payload];
          }
          return [...current, event.payload].slice(-50);
        });
      },
    );
    return () => {
      disposed = true;
      unlisten.then((dispose) => dispose()).catch(() => {});
    };
  }, []);

  async function installRuntime() {
    requestSequence.current += 1;
    const requestId = requestSequence.current;
    activeRequestIdRef.current = requestId;
    setInstalling(true);
    setProgressEvents([{
      requestId,
      stage: "resolving_version",
      message: "Preparing Node.js installation",
    }]);
    setError(null);
    try {
      const installed = await invoke<NodeRuntime>("install_node_runtime", {
        request: { requestId },
      });
      setRuntime(installed);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setInstalling(false);
      await detectRuntime();
    }
  }

  const progress = progressEvents[progressEvents.length - 1] ?? null;
  const progressPercent = progress?.totalBytes && progress.totalBytes > 0
    ? Math.min(100, Math.round((progress.downloadedBytes ?? 0) * 100 / progress.totalBytes))
    : null;

  return (
    <SettingsEditorDialog
      ariaLabel="Manage Node.js runtime"
      icon={<Terminal size={16} aria-hidden="true" />}
      onCancel={onCancel}
      saving={installing}
      subtitle="Dolores uses this runtime when an MCP server needs node or npx."
      title="Node.js runtime"
    >
      <div className="space-y-3 overflow-y-auto px-4 py-4 text-xs">
        {loading ? (
          <div className="flex items-center gap-2 text-zinc-500">
            <LoaderCircle size={14} className="animate-spin" aria-hidden="true" />
            Detecting Node.js and npx...
          </div>
        ) : runtime ? (
          <div className="rounded border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-emerald-200">
            <div className="font-medium">
              Node.js {runtime.version} · npx {runtime.npxVersion}
            </div>
            <div className="mt-1 text-[11px] text-emerald-300/80">
              {runtime.source === "managed" ? "Managed by Dolores" : "Detected from system PATH"}
            </div>
            <div className="mt-2 space-y-0.5 break-all font-mono text-[10px] text-emerald-300/70">
              <div>node: {runtime.nodePath}</div>
              <div>npx: {runtime.npxPath}</div>
            </div>
          </div>
        ) : (
          <div className="rounded border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-amber-200">
            Node.js or npx was not found. Install the latest Node.js runtime for MCP servers.
          </div>
        )}
        {installing && progress ? (
          <div className="rounded border border-sky-500/30 bg-sky-500/10 px-3 py-2 text-sky-200">
            <div className="flex items-center gap-2">
              <LoaderCircle size={14} className="animate-spin" aria-hidden="true" />
              <span>{progress.message}</span>
            </div>
            {progressPercent != null ? (
              <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-sky-950/40">
                <div className="h-full rounded-full bg-sky-400 transition-[width]" style={{ width: `${progressPercent}%` }} />
              </div>
            ) : null}
          </div>
        ) : null}
        {progressEvents.length > 0 ? (
          <div className="node-install-log rounded border border-zinc-800">
            <div className="border-b border-zinc-800 px-3 py-2 text-[11px] font-medium uppercase tracking-wide text-zinc-500">
              Installation log
            </div>
            <ol className="max-h-36 space-y-1 overflow-y-auto px-3 py-2 font-mono text-[10px] leading-5 text-zinc-400">
              {progressEvents.map((event, index) => (
                <li key={`${event.stage}:${index}`} className="flex gap-2">
                  <span className={event.stage === "failed" ? "text-rose-400" : event.stage === "completed" ? "text-emerald-400" : "text-sky-400"}>
                    {event.stage === "failed" ? "×" : event.stage === "completed" ? "✓" : "›"}
                  </span>
                  <span className="min-w-0 break-words">{event.message}</span>
                </li>
              ))}
            </ol>
          </div>
        ) : null}
        {error ? (
          <div className="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-2 text-xs leading-5 text-rose-200">
            {error}
          </div>
        ) : null}
        <div className="text-[11px] leading-5 text-zinc-500">
          The installer downloads Node.js from the official Node.js distribution mirror and keeps it inside Dolores&apos; data directory. It does not modify your system PATH.
        </div>
      </div>
      <div className="flex flex-wrap justify-end gap-2 border-t border-zinc-800 px-4 py-3">
        <button
          type="button"
          disabled={installing || loading}
          className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
          onClick={() => void detectRuntime()}
        >
          Detect again
        </button>
        <button
          type="button"
          disabled={installing}
          className="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
          onClick={() => void installRuntime()}
        >
          {installing ? "Installing..." : "Install latest Node.js"}
        </button>
      </div>
    </SettingsEditorDialog>
  );
}

function SettingsEditorDialog({
  ariaLabel,
  children,
  headerActions,
  icon,
  onBack,
  onCancel,
  saving,
  subtitle,
  title,
}: {
  ariaLabel: string;
  children: ReactNode;
  headerActions?: ReactNode;
  icon: ReactNode;
  onBack?: () => void;
  onCancel: () => void;
  saving: boolean;
  subtitle: string;
  title: string;
}) {
  useEffect(() => {
    function closeOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape" && !saving) {
        (onBack ?? onCancel)();
      }
    }
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [onBack, onCancel, saving]);

  return createPortal(
    <div
      className="startup-progress-overlay fixed inset-0 z-[70] grid place-items-center p-4"
      role="dialog"
      aria-modal="true"
      aria-label={ariaLabel}
      onMouseDown={() => {
        if (!saving) {
          onCancel();
        }
      }}
    >
      <div
        className="settings-editor-dialog startup-progress-dialog flex max-h-[88vh] flex-col overflow-hidden rounded-xl border shadow-2xl"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="flex items-center gap-3 border-b border-zinc-800 px-4 py-3">
          {onBack ? (
            <span className="grid size-9 shrink-0 place-items-center">
              <IconButton disabled={saving} label="Back" onClick={onBack}>
                <ArrowLeft size={15} aria-hidden="true" />
              </IconButton>
            </span>
          ) : (
            <span className="grid size-9 place-items-center rounded-lg bg-zinc-900 text-zinc-400">
              {icon}
            </span>
          )}
          <div className="min-w-0 flex-1">
            <div className="text-sm font-medium text-zinc-100">{title}</div>
            <div className="mt-0.5 text-[11px] text-zinc-500">{subtitle}</div>
          </div>
          {headerActions}
          <IconButton disabled={saving} label="Close" onClick={onCancel}>
            <X size={14} />
          </IconButton>
        </div>
        {children}
      </div>
    </div>,
    document.querySelector(".sidecar-shell") ?? document.body,
  );
}

function SessionManagementView({
  activeTab,
  childSessionOffset,
  onChildSessionOffsetChange,
  onTabChange,
  openChild,
  refreshKey,
  session,
}: {
  activeTab: SessionManagementTab;
  childSessionOffset: number;
  onChildSessionOffsetChange: (offset: number) => void;
  onTabChange: (tab: SessionManagementTab) => void;
  openChild: (child: ChildSessionSummary) => void;
  refreshKey: number;
  session: SessionSummary;
}) {
  return (
    <section className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="session-resource-tabs flex shrink-0 gap-1 overflow-x-auto border-b px-3 pt-2" role="tablist" aria-label="Session management sections">
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "resources"}
          className="session-resource-tab shrink-0 whitespace-nowrap rounded-t px-3 py-2 text-xs"
          onClick={() => onTabChange("resources")}
        >
          Resources
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "childSessions"}
          className="session-resource-tab shrink-0 whitespace-nowrap rounded-t px-3 py-2 text-xs"
          onClick={() => onTabChange("childSessions")}
        >
          Child sessions
        </button>
      </div>
      {activeTab === "resources" ? (
        <SessionResourcesView refreshKey={refreshKey} session={session} />
      ) : (
        <ChildSessionListView
          offset={childSessionOffset}
          parent={session}
          refreshKey={refreshKey}
          onOffsetChange={onChildSessionOffsetChange}
          openChild={openChild}
        />
      )}
    </section>
  );
}

function SessionResourcesView({
  refreshKey,
  session,
}: {
  refreshKey: number;
  session: SessionSummary;
}) {
  const [settings, setSettings] = useState<SessionResourceSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [savingKey, setSavingKey] = useState<string | null>(null);
  const [localError, setLocalError] = useState<string | null>(null);
  const [ruleEditorKind, setRuleEditorKind] = useState<SessionResourceKind | null>(null);

  useEffect(() => {
    let disposed = false;
    setLoading(true);
    setLocalError(null);
    invoke<SessionResourceSettings>("get_session_resource_settings", {
      request: { sessionId: session.id },
    })
      .then((value) => {
        if (!disposed) setSettings(value);
      })
      .catch((caught) => {
        if (!disposed) setLocalError(errorMessage(caught));
      })
      .finally(() => {
        if (!disposed) setLoading(false);
      });
    return () => {
      disposed = true;
    };
  }, [refreshKey, session.id]);

  async function saveRule(
    kind: SessionResourceKind,
    targetId: string,
    effect: SessionRuleEffect,
  ): Promise<boolean> {
    setSavingKey(`${kind}:${targetId}`);
    setLocalError(null);
    try {
      setSettings(await invoke<SessionResourceSettings>("save_session_resource_rule", {
        request: {
          sessionId: session.id,
          resourceKind: kind,
          targetId,
          effect,
        },
      }));
      return true;
    } catch (caught) {
      setLocalError(errorMessage(caught));
      return false;
    } finally {
      setSavingKey(null);
    }
  }

  async function deleteRule(kind: SessionResourceKind, targetId: string) {
    setSavingKey(`${kind}:${targetId}`);
    setLocalError(null);
    try {
      setSettings(await invoke<SessionResourceSettings>("delete_session_resource_rule", {
        request: {
          sessionId: session.id,
          resourceKind: kind,
          targetId,
        },
      }));
    } catch (caught) {
      setLocalError(errorMessage(caught));
    } finally {
      setSavingKey(null);
    }
  }

  return (
    <section className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="min-h-0 flex-1 overflow-y-auto px-3 py-3">
        <div className="space-y-4">
          {loading ? (
            <div className="flex items-center gap-2 text-xs text-zinc-500">
              <LoaderCircle size={14} className="animate-spin" aria-hidden="true" />
              Loading session resources...
            </div>
          ) : settings ? (
            <SessionResourceRuleSection
              items={settings.mcpServers}
              kind="mcp_server"
              label="MCP servers"
              rules={settings.mcpRules}
              savingKey={savingKey}
              onAdd={() => {
                setLocalError(null);
                setRuleEditorKind("mcp_server");
              }}
              onDelete={(targetId) => void deleteRule("mcp_server", targetId)}
            />
          ) : null}
          {localError ? (
            <div className="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-2 text-xs leading-5 text-rose-200">
              {localError}
            </div>
          ) : null}
          <div className="session-resource-notice rounded border px-3 py-2 text-[11px] leading-5">
            Exclude rules override includes. Changes apply the next time this session runtime starts; global disabled state and agent permissions still take priority.
          </div>
        </div>
      </div>
      {ruleEditorKind && settings ? (
        <SessionResourceRuleDialog
          key={ruleEditorKind}
          error={localError}
          items={settings.mcpServers}
          kind={ruleEditorKind}
          rules={settings.mcpRules}
          saving={savingKey != null}
          onCancel={() => {
            setLocalError(null);
            setRuleEditorKind(null);
          }}
          onSave={async (targetId, effect) => {
            const saved = await saveRule(ruleEditorKind, targetId, effect);
            if (saved) setRuleEditorKind(null);
          }}
        />
      ) : null}
    </section>
  );
}

function SessionResourceRuleSection({
  items,
  kind,
  label,
  onAdd,
  onDelete,
  rules,
  savingKey,
}: {
  items: SessionResourceItem[];
  kind: SessionResourceKind;
  label: string;
  onAdd: () => void;
  onDelete: (targetId: string) => void;
  rules: SessionResourceRule[];
  savingKey: string | null;
}) {
  const wildcardLabel = "All MCP servers";
  const resourceById = new Map(items.map((item) => [item.id, item]));

  return (
    <section className="session-resource-panel overflow-hidden rounded-lg border">
      <div className="session-resource-header flex items-center gap-3 border-b px-3 py-2.5">
        <div className="min-w-0 flex-1">
          <div className="text-xs font-medium text-zinc-200">{label}</div>
          <div className="mt-0.5 text-[10px] text-zinc-500">
            Rules are evaluated in order-independent form; exclude takes priority.
          </div>
        </div>
        <button
          type="button"
          disabled={savingKey != null}
          className="session-resource-add-button flex shrink-0 items-center gap-1.5 rounded px-2 py-1.5 text-[11px] disabled:opacity-50"
          onClick={onAdd}
        >
          <Plus size={12} aria-hidden="true" />
          Add rule
        </button>
      </div>
      <div className="p-1.5">
        {rules.length === 0 ? (
          <div className="px-2 py-5 text-center text-[11px] leading-5 text-zinc-500">
            No rules. This session will not load any MCP servers.
          </div>
        ) : (
          rules.map((rule) => {
            const item = resourceById.get(rule.targetId);
            const name = rule.targetId === "*" ? wildcardLabel : item?.name ?? rule.targetId;
            const details = rule.targetId === "*"
              ? "Matches every globally available resource"
              : item
                ? item.globallyAvailable
                  ? item.details || item.id
                  : "Resource is unavailable in global settings"
                : "Resource no longer exists in global settings";
            return (
              <div key={rule.targetId} className="session-resource-item flex items-center gap-3 rounded-md px-2 py-2">
                <span className={`session-resource-rule-effect session-resource-rule-effect-${rule.effect} shrink-0 rounded px-1.5 py-0.5 text-[10px] font-medium uppercase tracking-wide`}>
                  {rule.effect}
                </span>
                <div className="min-w-0 flex-1">
                  <div className="truncate text-xs text-zinc-200" title={name}>{name}</div>
                  <div className="mt-0.5 truncate text-[10px] text-zinc-500" title={`${rule.targetId} · ${details}`}>
                    {rule.targetId} · {details}
                  </div>
                </div>
                {savingKey === `${kind}:${rule.targetId}` ? (
                  <LoaderCircle size={13} className="shrink-0 animate-spin text-sky-400" aria-hidden="true" />
                ) : (
                  <IconButton
                    disabled={savingKey != null}
                    label={`Delete ${rule.effect} rule for ${name}`}
                    onClick={() => onDelete(rule.targetId)}
                  >
                    <Trash2 size={13} aria-hidden="true" />
                  </IconButton>
                )}
              </div>
            );
          })
        )}
      </div>
    </section>
  );
}

function SessionResourceRuleDialog({
  error,
  items,
  kind,
  onCancel,
  onSave,
  rules,
  saving,
}: {
  error: string | null;
  items: SessionResourceItem[];
  kind: SessionResourceKind;
  onCancel: () => void;
  onSave: (targetId: string, effect: SessionRuleEffect) => Promise<void>;
  rules: SessionResourceRule[];
  saving: boolean;
}) {
  const includeAll = rules.some((rule) => rule.targetId === "*" && rule.effect === "include");
  const initialEffect: SessionRuleEffect = includeAll ? "exclude" : "include";
  const [effect, setEffect] = useState<SessionRuleEffect>(initialEffect);
  const [targetId, setTargetId] = useState(
    initialEffect === "exclude" ? items[0]?.id ?? "" : items[0]?.id ?? "*",
  );
  const wildcardLabel = "All MCP servers";
  const resourceLabel = "MCP server";

  function changeEffect(nextEffect: SessionRuleEffect) {
    setEffect(nextEffect);
    if (nextEffect === "exclude" && targetId === "*") {
      setTargetId(items[0]?.id ?? "");
    } else if (nextEffect === "include" && !targetId) {
      setTargetId("*");
    }
  }

  return (
    <SettingsEditorDialog
      ariaLabel={`Add ${resourceLabel} rule`}
      icon={<SlidersHorizontal size={16} aria-hidden="true" />}
      onCancel={onCancel}
      saving={saving}
      subtitle="Add or replace one explicit include or exclude rule."
      title={`Add ${resourceLabel} rule`}
    >
      <form
        className="flex min-h-0 flex-1 flex-col"
        onSubmit={(event) => {
          event.preventDefault();
          if (targetId && !saving) void onSave(targetId, effect);
        }}
      >
        <div className="grid gap-3 px-4 py-4">
          <label className="block">
            <div className="text-[11px] uppercase tracking-wide text-zinc-500">Effect</div>
            <select
              className="session-resource-rule-select mt-1 h-8 w-full rounded border px-2 text-xs"
              value={effect}
              onChange={(event) => changeEffect(event.target.value as SessionRuleEffect)}
            >
              <option value="include">Include</option>
              <option value="exclude">Exclude</option>
            </select>
          </label>
          <label className="block">
            <div className="text-[11px] uppercase tracking-wide text-zinc-500">Target</div>
            <select
              className="session-resource-rule-select mt-1 h-8 w-full rounded border px-2 text-xs"
              value={targetId}
              onChange={(event) => setTargetId(event.target.value)}
            >
              {effect === "include" ? <option value="*">{wildcardLabel}</option> : null}
              {items.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.name}{item.globallyAvailable ? "" : " (globally unavailable)"}
                </option>
              ))}
            </select>
          </label>
          {error ? (
            <div className="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-2 text-xs leading-5 text-rose-200">
              {error}
            </div>
          ) : null}
        </div>
        <div className="mt-auto flex justify-end gap-2 border-t border-zinc-800 px-4 py-3">
          <button
            type="button"
            disabled={saving}
            className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
            onClick={onCancel}
          >
            Cancel
          </button>
          <button
            type="submit"
            disabled={!targetId || saving}
            className="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
          >
            {saving ? "Saving..." : "Save rule"}
          </button>
        </div>
      </form>
    </SettingsEditorDialog>
  );
}

function McpServerDialog({
  onCancel,
  onDelete,
  onSave,
  saving,
  server,
}: {
  onCancel: () => void;
  onDelete?: () => void;
  onSave: (request: SaveMcpServerRequest) => void;
  saving: boolean;
  server?: McpServerSettings;
}) {
  const editing = Boolean(server);
  const [testing, setTesting] = useState(false);
  return (
    <SettingsEditorDialog
      ariaLabel={editing ? "Edit MCP server" : "Add MCP server"}
      icon={<Terminal size={16} aria-hidden="true" />}
      onCancel={onCancel}
      saving={saving || testing}
      subtitle="Configure a local command or remote MCP endpoint."
      title={editing ? "Edit MCP server" : "Add MCP server"}
    >
      <McpServerForm
        dialog
        onCancel={onCancel}
        onDelete={onDelete}
        onSave={onSave}
        onTestingChange={setTesting}
        saving={saving}
        server={server}
      />
    </SettingsEditorDialog>
  );
}

function McpServerCard({
  onEdit,
  saving,
  server,
  setMcpServerEnabled,
}: {
  onEdit: (server: McpServerSettings) => void;
  saving: boolean;
  server: McpServerSettings;
  setMcpServerEnabled: (server: McpServerSettings, enabled: boolean) => void;
}) {
  const [detailsOpen, setDetailsOpen] = useState(false);

  return (
    <>
      <div className="rounded border border-zinc-800 bg-zinc-950/60 p-2 hover:bg-zinc-900/60">
        <div className="flex items-start gap-2">
          <div className="mt-1 shrink-0">
            <SettingsCheckbox
              checked={server.enabled}
              disabled={saving}
              hideLabel
              label="Enabled"
              onChange={(checked) => setMcpServerEnabled(server, checked)}
            />
          </div>
          <McpServerIcon iconDataUrl={server.iconDataUrl} />
          <div className="min-w-0 flex-1">
            <div className="flex min-w-0 items-center gap-2">
              <div className="truncate text-sm font-medium text-zinc-100">{server.name}</div>
              <span className="rounded border border-zinc-700 px-1.5 py-0.5 text-[11px] text-zinc-300">
                {server.transport}
              </span>
              {!server.enabled ? (
                <span className="rounded border border-amber-500/40 bg-amber-500/10 px-1.5 py-0.5 text-[11px] text-amber-200">
                  Disabled
                </span>
              ) : null}
            </div>
            {server.description ? (
              <div className="mt-1 truncate text-xs text-zinc-500" title={server.description}>
                {server.description}
              </div>
            ) : null}
          </div>
          <IconButton
            label={`View MCP server details for ${server.name}`}
            onClick={() => setDetailsOpen(true)}
          >
            <Eye size={13} aria-hidden="true" />
          </IconButton>
          <IconButton
            label="Edit MCP server"
            onClick={() => onEdit(server)}
          >
            <Edit3 size={13} aria-hidden="true" />
          </IconButton>
        </div>
      </div>
      {detailsOpen ? (
        <McpServerDetailsDialog server={server} onCancel={() => setDetailsOpen(false)} />
      ) : null}
    </>
  );
}

function McpServerIcon({ iconDataUrl }: { iconDataUrl: string | null }) {
  const [failedIcon, setFailedIcon] = useState<string | null>(null);
  const showImage = iconDataUrl != null && failedIcon !== iconDataUrl;

  return (
    <span
      className="grid size-7 shrink-0 place-items-center overflow-hidden rounded border border-zinc-800 bg-zinc-900/70 text-zinc-400"
      aria-hidden="true"
    >
      {showImage ? (
        <img
          src={iconDataUrl}
          alt=""
          className="size-full object-contain p-0.5"
          onError={() => setFailedIcon(iconDataUrl)}
        />
      ) : (
        <Server size={15} aria-hidden="true" />
      )}
    </span>
  );
}

function McpServerTestResult({ state }: { state: McpServerTestState | null }) {
  if (!state) {
    return null;
  }

  const testing = state.status === "testing";
  return (
    <section aria-live="polite">
      {testing ? (
        <div className="rounded border border-sky-500/35 bg-sky-500/10 px-3 py-3 text-sky-200">
          <div className="flex items-center gap-2">
            <LoaderCircle size={14} className="animate-spin" aria-hidden="true" />
            <span>Connecting and discovering tools...</span>
          </div>
        </div>
      ) : state.status === "success" ? (
        <div className="rounded border border-emerald-500/35 bg-emerald-500/10 px-3 py-3 text-emerald-200">
          <div className="font-medium">Connection successful</div>
          <div className="mt-1 text-[11px] text-emerald-300/80">
            Discovered {state.toolNames.length} {state.toolNames.length === 1 ? "tool" : "tools"}.
          </div>
          {state.toolNames.length > 0 ? (
            <ul className="mt-3 max-h-48 space-y-1 overflow-y-auto rounded border border-emerald-500/20 bg-emerald-950/20 px-3 py-2 font-mono text-[11px] leading-5">
              {state.toolNames.map((name, index) => (
                <li key={`${name}:${index}`} className="break-all">{name}</li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : (
        <div className="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-3 text-rose-200">
          <div className="font-medium">Connection failed</div>
          <div className="mt-2 whitespace-pre-wrap break-words text-[11px] leading-5 text-rose-200/85">
            {state.error || "Unknown MCP server error"}
          </div>
        </div>
      )}
    </section>
  );
}

function McpServerDetailsDialog({
  onCancel,
  server,
}: {
  onCancel: () => void;
  server: McpServerSettings;
}) {
  const [testState, setTestState] = useState<McpServerTestState | null>(null);
  const testing = testState?.status === "testing";

  async function testMcpServer() {
    setTestState({ status: "testing", toolNames: [], error: null });
    try {
      const tools = await invoke<TestMcpServerTool[]>("test_mcp_server", {
        request: mcpServerRequestFromSettings(server),
      });
      setTestState({
        status: "success",
        toolNames: tools.map((tool) => tool.name),
        error: null,
      });
    } catch (caught) {
      setTestState({
        status: "error",
        toolNames: [],
        error: errorMessage(caught),
      });
    }
  }

  return (
    <SettingsEditorDialog
      ariaLabel={`MCP server details for ${server.name}`}
      headerActions={
        <button
          type="button"
          disabled={testing}
          className="flex items-center gap-1.5 rounded border border-sky-500/40 px-2.5 py-1.5 text-xs text-sky-200 hover:bg-sky-500/10 disabled:opacity-50"
          onClick={() => void testMcpServer()}
        >
          {testing ? (
            <LoaderCircle size={13} className="animate-spin" aria-hidden="true" />
          ) : (
            <FlaskConical size={13} aria-hidden="true" />
          )}
          {testState ? "Test again" : "Test server"}
        </button>
      }
      icon={<Eye size={16} aria-hidden="true" />}
      onCancel={onCancel}
      saving={testing}
      subtitle={server.details || "MCP server configuration"}
      title={server.name}
    >
      <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-4 text-xs">
        <McpServerTestResult state={testState} />
        <McpServerDetails server={server} />
      </div>
      <div className="flex justify-end border-t border-zinc-800 px-4 py-3">
        <button
          type="button"
          className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800"
          onClick={onCancel}
        >
          Close
        </button>
      </div>
    </SettingsEditorDialog>
  );
}

function mcpServerRequestFromSettings(server: McpServerSettings): SaveMcpServerRequest {
  return {
    id: server.id,
    name: server.name,
    description: server.description,
    tags: server.tags,
    enabled: server.enabled,
    transport: normalizeMcpTransport(server.transport),
    command: server.command,
    args: server.args,
    cwd: server.cwd,
    envJson: server.envJson,
    url: server.url,
    headersJson: server.headersJson,
    auth: server.auth,
    hasAuth: server.hasAuth,
    timeoutMs: server.timeoutMs,
    connectTimeoutMs: server.connectTimeoutMs,
    toolsInclude: server.toolsInclude,
    toolsExclude: server.toolsExclude,
    allowedAgentKinds: server.allowedAgentKinds,
    commandToolsJson: server.commandToolsJson,
  };
}

function McpServerDetails({ server }: { server: McpServerSettings }) {
  const rows =
    server.transport === "streamable_http"
      ? [
          ["URL", server.url],
          ["Headers", server.headersJson],
          ["Bearer token", server.hasAuth ? "Configured" : "Not set"],
        ]
      : server.transport === "command"
      ? [
          ["Program", server.command],
          ["Base arguments", server.args],
          ["Working directory", server.cwd],
          ["Environment", server.envJson],
          ["Declared tools", server.commandToolsJson],
        ]
      : [
          ["Command", server.command],
          ["Arguments", server.args],
          ["Working directory", server.cwd],
          ["Environment", server.envJson],
        ];
  return (
    <div className="space-y-2">
      <SettingsField label="Status" value={server.enabled ? "Enabled" : "Disabled"} />
      <SettingsField label="Transport" value={server.transport} />
      <SettingsField label="Version" value={server.version || "Not set"} />
      <SettingsField label="Description" value={server.description || "Not set"} />
      <SettingsField label="Tags" value={server.tags.join(", ") || "None"} />
      {rows.map(([label, value]) => (
        <SettingsField key={label} label={label} value={value || "Not set"} />
      ))}
      <SettingsField label="Include tools" value={server.toolsInclude || "All tools"} />
      <SettingsField label="Exclude tools" value={server.toolsExclude || "None"} />
      <SettingsField
        label="Available to agents"
        value={server.allowedAgentKinds.map(formatAgentKindLabel).join(", ") || "None"}
      />
      <SettingsField
        label="Home directory"
        value={server.homeDirResolved || server.homeDir || "Not set"}
      />
    </div>
  );
}

function McpServerForm({
  dialog = false,
  onCancel,
  onDelete,
  onSave,
  onTestingChange,
  saving,
  server,
}: {
  dialog?: boolean;
  onCancel: () => void;
  onDelete?: () => void;
  onSave: (request: SaveMcpServerRequest) => void;
  onTestingChange?: (testing: boolean) => void;
  saving: boolean;
  server?: McpServerSettings;
}) {
  const [name, setName] = useState(server?.name ?? "");
  const [description, setDescription] = useState(server?.description ?? "");
  const [tags, setTags] = useState(server?.tags.join(", ") ?? "");
  const [enabled, setEnabled] = useState(server?.enabled ?? true);
  const [transport, setTransport] = useState(server?.transport ?? "stdio");
  const [command, setCommand] = useState(server?.command ?? "");
  const [args, setArgs] = useState(server?.args ?? "");
  const [cwd, setCwd] = useState(server?.cwd ?? "${workspace}");
  const [envJson, setEnvJson] = useState(server?.envJson ?? "{}");
  const [url, setUrl] = useState(server?.url ?? "");
  const [headersJson, setHeadersJson] = useState(server?.headersJson ?? "{}");
  const [auth, setAuth] = useState(server?.auth ?? "");
  const [hasAuth, setHasAuth] = useState(server?.hasAuth ?? false);
  const [timeoutMs, setTimeoutMs] = useState(server?.timeoutMs ?? "120000");
  const [connectTimeoutMs, setConnectTimeoutMs] = useState(server?.connectTimeoutMs ?? "10000");
  const [toolsInclude, setToolsInclude] = useState(server?.toolsInclude ?? "");
  const [toolsExclude, setToolsExclude] = useState(server?.toolsExclude ?? "");
  const [allowedAgentKinds, setAllowedAgentKinds] = useState(
    server?.allowedAgentKinds ?? ["main", "sub"],
  );
  const [commandToolsJson, setCommandToolsJson] = useState(
    server?.commandToolsJson ?? JSON.stringify([
      {
        name: "run",
        description: "Run the configured command",
        readonly: false,
        command_path: [],
        args: [],
        input_schema: { type: "object", properties: {} },
        input: { type: "arguments" },
        output: "raw",
        success_exit_codes: [0],
      },
    ], null, 2),
  );
  const [testing, setTesting] = useState(false);
  const [testedFingerprint, setTestedFingerprint] = useState<string | null>(null);
  const [testedToolNames, setTestedToolNames] = useState<string[]>([]);
  const [testError, setTestError] = useState<string | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [importSource, setImportSource] = useState("");
  const [importError, setImportError] = useState<string | null>(null);
  const [importCandidates, setImportCandidates] = useState<ImportedMcpServer[]>([]);
  const [selectedImportIndex, setSelectedImportIndex] = useState(0);
  const normalizedTransport = normalizeMcpTransport(transport);
  const request: SaveMcpServerRequest = {
    id: server?.id,
    name,
    description,
    tags: tags.split(/[,\n]/).map((tag) => tag.trim()).filter(Boolean),
    enabled,
    transport: normalizedTransport,
    command,
    args,
    cwd,
    envJson,
    url,
    headersJson,
    auth,
    hasAuth: hasAuth || Boolean(auth.trim()),
    timeoutMs,
    connectTimeoutMs,
    toolsInclude,
    toolsExclude,
    allowedAgentKinds,
    commandToolsJson,
  };
  const requestFingerprint = JSON.stringify(request);
  const testPassed = testedFingerprint === requestFingerprint;
  const testStale = testedFingerprint != null && !testPassed;

  function clearTestResult() {
    setTestedFingerprint(null);
    setTestedToolNames([]);
    setTestError(null);
  }

  function applyImportedServer(imported: ImportedMcpServer) {
    setName(imported.name);
    setEnabled(imported.enabled);
    setTransport(imported.transport);
    setCommand(imported.command);
    setArgs(imported.args.join("\n"));
    setCwd(imported.cwd || "${workspace}");
    setEnvJson(JSON.stringify(imported.env, null, 2));
    setUrl(imported.url);
    setHeadersJson(JSON.stringify(imported.headers, null, 2));
    setAuth(imported.auth);
    setHasAuth(Boolean(imported.auth));
    clearTestResult();
    setImportCandidates([]);
    setImportError(null);
    setImportOpen(false);
  }

  function parseImportSource() {
    try {
      const imported = parseMcpServersImport(importSource);
      setImportError(null);
      if (imported.length === 1) {
        applyImportedServer(imported[0]);
        return;
      }
      setImportCandidates(imported);
      setSelectedImportIndex(0);
    } catch (caught) {
      setImportCandidates([]);
      setImportError(errorMessage(caught));
    }
  }

  async function testServer() {
    const testedRequest = request;
    const fingerprint = requestFingerprint;
    setTesting(true);
    onTestingChange?.(true);
    clearTestResult();
    try {
      const tools = await invoke<TestMcpServerTool[]>("test_mcp_server", {
        request: testedRequest,
      });
      setTestedToolNames(tools.map((tool) => tool.name));
      setTestedFingerprint(fingerprint);
    } catch (caught) {
      setTestError(errorMessage(caught));
    } finally {
      setTesting(false);
      onTestingChange?.(false);
    }
  }

  const fields = (
    <>
      {!server ? (
        <div className="mcp-import-panel rounded border">
          <button
            type="button"
            className="mcp-import-trigger flex w-full items-center justify-between gap-3 px-3 py-2 text-left text-xs"
            onClick={() => setImportOpen((current) => !current)}
          >
            <span>Import MCP JSON</span>
            <ChevronDown
              size={14}
              className={`shrink-0 transition-transform ${importOpen ? "rotate-180" : ""}`}
              aria-hidden="true"
            />
          </button>
          {importOpen ? (
            <div className="mcp-import-body space-y-2 border-t p-3">
              <textarea
                className="mcp-import-textarea min-h-36 w-full resize-y rounded border px-2 py-1.5 font-mono text-xs leading-5 outline-none focus:border-sky-500"
                placeholder="Paste a JSON object containing an mcpServers map"
                value={importSource}
                onChange={(event) => {
                  setImportSource(event.target.value);
                  setImportCandidates([]);
                  setImportError(null);
                }}
              />
              <div className="mcp-import-help text-[11px] leading-5">
                Import only fills the form. Commands run only when you test the connection.
              </div>
              {importError ? (
                <div className="rounded border border-rose-500/35 bg-rose-500/10 px-2.5 py-2 text-xs leading-5 text-rose-200">
                  {importError}
                </div>
              ) : null}
              {importCandidates.length > 1 ? (
                <label className="block">
                  <div className="text-[11px] uppercase tracking-wide text-zinc-500">
                    Select server
                  </div>
                  <select
                    className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
                    value={selectedImportIndex}
                    onChange={(event) => setSelectedImportIndex(Number(event.target.value))}
                  >
                    {importCandidates.map((candidate, index) => (
                      <option key={`${candidate.name}:${index}`} value={index}>
                        {candidate.name}
                      </option>
                    ))}
                  </select>
                </label>
              ) : null}
              <div className="flex flex-wrap justify-end gap-2">
                {importCandidates.length > 1 ? (
                  <button
                    type="button"
                    className="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400"
                    onClick={() => applyImportedServer(importCandidates[selectedImportIndex])}
                  >
                    Use selected server
                  </button>
                ) : (
                  <button
                    type="button"
                    className="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
                    onClick={parseImportSource}
                  >
                    Import configuration
                  </button>
                )}
              </div>
            </div>
          ) : null}
        </div>
      ) : null}
      <SettingsInput label="Name" value={name} onChange={setName} />
      <SettingsTextarea label="Description" value={description} onChange={setDescription} />
      <SettingsInput label="Tags" value={tags} onChange={setTags} />
      <label className="block">
        <div className="text-[11px] uppercase tracking-wide text-zinc-500">Transport</div>
        <select
          className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          value={normalizedTransport}
          onChange={(event) => setTransport(event.target.value)}
        >
          <option value="stdio">stdio</option>
          <option value="streamable_http">streamable_http</option>
          <option value="command">command</option>
        </select>
      </label>
      <div className="flex flex-wrap gap-x-5 gap-y-2">
        <SettingsCheckbox checked={enabled} label="Enabled" onChange={setEnabled} />
      </div>
      <fieldset>
        <legend className="text-[11px] uppercase tracking-wide text-zinc-500">
          Available to agents
        </legend>
        <div className="mt-2 flex flex-wrap gap-x-4 gap-y-2">
          {(["main", "sub", "recovery"] as const).map((agentKind) => (
            <SettingsCheckbox
              key={agentKind}
              checked={allowedAgentKinds.includes(agentKind)}
              disabled={
                allowedAgentKinds.length === 1 && allowedAgentKinds.includes(agentKind)
              }
              label={formatAgentKindLabel(agentKind)}
              onChange={(checked) => {
                setAllowedAgentKinds((current) =>
                  checked
                    ? [...current, agentKind]
                    : current.filter((value) => value !== agentKind),
                );
              }}
            />
          ))}
        </div>
      </fieldset>
      {normalizedTransport === "stdio" || normalizedTransport === "command" ? (
        <>
          <SettingsInput
            label={normalizedTransport === "command" ? "Program" : "Command"}
            value={command}
            onChange={setCommand}
          />
          <SettingsTextarea
            label={normalizedTransport === "command" ? "Base arguments" : "Arguments"}
            value={args}
            onChange={setArgs}
            placeholder="One argument per line"
          />
          <SettingsInput label="Working directory" value={cwd} onChange={setCwd} />
          <SettingsTextarea label="Environment JSON" value={envJson} onChange={setEnvJson} />
          {normalizedTransport === "command" ? (
            <SettingsTextarea
              label="Declared tools JSON"
              value={commandToolsJson}
              onChange={setCommandToolsJson}
              placeholder="JSON array of command tool declarations"
            />
          ) : null}
        </>
      ) : (
        <>
          <SettingsInput label="URL" value={url} onChange={setUrl} />
          <SettingsTextarea label="Headers JSON" value={headersJson} onChange={setHeadersJson} />
          <SettingsInput label="Bearer token" type="password" value={auth} onChange={setAuth} />
          {server?.hasAuth ? (
            <SettingsCheckbox
              checked={hasAuth}
              label="Keep stored bearer token"
              onChange={setHasAuth}
            />
          ) : null}
        </>
      )}
      <div className="grid grid-cols-1 gap-2 min-[420px]:grid-cols-2">
        <SettingsInput label="Call timeout ms" value={timeoutMs} onChange={setTimeoutMs} />
        <SettingsInput
          label="Connect timeout ms"
          value={connectTimeoutMs}
          onChange={setConnectTimeoutMs}
        />
      </div>
      <SettingsTextarea
        label="Include tools"
        value={toolsInclude}
        onChange={setToolsInclude}
        placeholder="One tool name per line. Empty means all."
      />
      <SettingsTextarea
        label="Exclude tools"
        value={toolsExclude}
        onChange={setToolsExclude}
        placeholder="One tool name per line"
      />
    </>
  );

  return (
    <form
      className={dialog ? "flex min-h-0 flex-1 flex-col" : "space-y-2"}
      onSubmit={(event) => {
        event.preventDefault();
        if (!testPassed) {
          setTestError("Test the current configuration successfully before saving.");
          return;
        }
        onSave(request);
      }}
    >
      {dialog ? (
        <>
          <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-3">
            {fields}
            {testing ? (
              <div className="rounded border border-sky-500/35 bg-sky-500/10 px-3 py-2 text-xs text-sky-200">
                Connecting and discovering tools...
              </div>
            ) : testPassed ? (
              <div className="rounded border border-emerald-500/35 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-200">
                <div>Connection successful. Discovered {testedToolNames.length} tools.</div>
                <div className="mt-1 truncate text-[11px] text-emerald-300/80" title={testedToolNames.join(", ")}>
                  {testedToolNames.join(", ")}
                </div>
              </div>
            ) : testError ? (
              <div className="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-2 text-xs leading-5 text-rose-200">
                {testError}
              </div>
            ) : testStale ? (
              <div className="rounded border border-amber-500/35 bg-amber-500/10 px-3 py-2 text-xs text-amber-200">
                Configuration changed. Test it again before saving.
              </div>
            ) : (
              <div className="rounded border border-zinc-700 bg-zinc-900 px-3 py-2 text-xs text-zinc-400">
                Test the connection and tool discovery before saving.
              </div>
            )}
          </div>
          <div className="flex flex-wrap justify-end gap-2 border-t border-zinc-800 px-4 py-3">
            <button
              type="button"
              disabled={saving || testing}
              className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
              onClick={onCancel}
            >
              Cancel
            </button>
            {onDelete ? (
              <button
                type="button"
                disabled={saving || testing}
                className="rounded border border-rose-500/40 px-3 py-1.5 text-xs text-rose-200 hover:bg-rose-500/10 disabled:opacity-50"
                onClick={onDelete}
              >
                Delete server
              </button>
            ) : null}
            <button
              type="button"
              disabled={saving || testing}
              className="rounded border border-sky-500/40 px-3 py-1.5 text-xs text-sky-200 hover:bg-sky-500/10 disabled:opacity-50"
              onClick={() => void testServer()}
            >
              {testing ? "Testing..." : testPassed ? "Test again" : "Test connection"}
            </button>
            <button
              type="submit"
              disabled={saving || testing || !testPassed}
              className="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
            >
              {saving ? "Saving..." : server ? "Save server" : "Add server"}
            </button>
          </div>
        </>
      ) : (
        <>
          {fields}
          <SettingsFormActions
            deleteLabel={onDelete ? "Delete MCP server" : undefined}
            saving={saving}
            saveLabel="Save server"
            onCancel={onCancel}
            onDelete={onDelete}
          />
        </>
      )}
    </form>
  );
}

function ProviderListItem({
  expanded,
  modelCount,
  onAddModel,
  onDelete,
  onEdit,
  onToggle,
  provider,
  saving,
}: {
  expanded: boolean;
  modelCount: number;
  onAddModel: () => void;
  onDelete: () => void;
  onEdit: () => void;
  onToggle: () => void;
  provider: ProviderSettings;
  saving: boolean;
}) {
  const providerName = provider.name || provider.baseUrl;

  return (
    <div className="model-provider-row">
      <button
        type="button"
        className="model-provider-open"
        aria-expanded={expanded}
        aria-label={`${expanded ? "Collapse" : "Expand"} ${providerName}, ${modelCount} ${modelCount === 1 ? "model" : "models"}`}
        title={provider.baseUrl}
        onClick={onToggle}
      >
        <ChevronRight
          className={`model-provider-chevron ${expanded ? "is-expanded" : ""}`}
          size={13}
          aria-hidden="true"
        />
        <span className="model-provider-name">{providerName}</span>
        <span className="model-provider-count">{modelCount}</span>
      </button>
      <button
        type="button"
        className="model-provider-action"
        disabled={saving}
        title="Add model"
        aria-label={`Add model to ${providerName}`}
        onClick={onAddModel}
      >
        <Plus size={14} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="model-provider-action"
        disabled={saving}
        title="Edit provider"
        aria-label={`Edit ${providerName}`}
        onClick={onEdit}
      >
        <Edit3 size={14} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="model-provider-action model-provider-delete"
        disabled={saving}
        title="Delete provider"
        aria-label={`Delete ${providerName}`}
        onClick={onDelete}
      >
        <Trash2 size={14} aria-hidden="true" />
      </button>
    </div>
  );
}

function ProviderModelListItem({
  model,
  onDelete,
  onEdit,
  onSetDefault,
  saving,
}: {
  model: ModelSettings;
  onDelete: () => void;
  onEdit: () => void;
  onSetDefault: () => void;
  saving: boolean;
}) {
  return (
    <div className="model-provider-model-row">
      <button
        type="button"
        className="model-provider-model-open"
        title={model.apiModel}
        onClick={onEdit}
      >
        <span className="truncate">{model.name || model.apiModel}</span>
      </button>
      <button
        type="button"
        className={`model-provider-action model-default-action ${model.isDefault ? "is-default" : ""}`}
        disabled={saving}
        title={model.isDefault ? "Default model" : "Set default"}
        aria-label={model.isDefault ? "Default model" : "Set default"}
        aria-pressed={model.isDefault}
        onClick={onSetDefault}
      >
        <Star
          size={13}
          fill={model.isDefault ? "currentColor" : "none"}
          aria-hidden="true"
        />
      </button>
      <button
        type="button"
        className="model-provider-action"
        disabled={saving}
        title="Edit model"
        aria-label={`Edit ${model.name || model.apiModel}`}
        onClick={onEdit}
      >
        <Edit3 size={13} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="model-provider-action model-provider-delete"
        disabled={saving}
        title="Delete model"
        aria-label={`Delete ${model.name || model.apiModel}`}
        onClick={onDelete}
      >
        <Trash2 size={13} aria-hidden="true" />
      </button>
    </div>
  );
}

function ProviderIcon({ iconDataUrl }: { iconDataUrl: string | null }) {
  const [failedIcon, setFailedIcon] = useState<string | null>(null);
  const showImage = iconDataUrl != null && failedIcon !== iconDataUrl;

  return (
    <span
      className="provider-icon grid size-7 shrink-0 place-items-center overflow-hidden rounded border border-zinc-800 bg-zinc-900/70 text-zinc-400"
      aria-hidden="true"
    >
      {showImage ? (
        <img
          src={iconDataUrl}
          alt=""
          className="size-full object-contain p-0.5"
          onError={() => setFailedIcon(iconDataUrl)}
        />
      ) : (
        <Server size={15} aria-hidden="true" />
      )}
    </span>
  );
}

function ProviderDialog({
  onCancel,
  onDelete,
  onSave,
  provider,
  providerTemplates,
  saving,
}: {
  onCancel: () => void;
  onDelete?: () => void;
  onSave: (request: SaveProviderRequest) => void;
  provider?: ProviderSettings;
  providerTemplates: ProviderTemplate[];
  saving: boolean;
}) {
  const editing = Boolean(provider);
  return (
    <SettingsEditorDialog
      ariaLabel={editing ? "Edit provider" : "Add provider"}
      icon={<Code2 size={16} aria-hidden="true" />}
      onCancel={onCancel}
      saving={saving}
      subtitle={
        editing
          ? "Update the provider endpoint and credentials."
          : "Configure an API provider and optionally import its model templates."
      }
      title={editing ? "Edit provider" : "Add provider"}
    >
      <ProviderForm
        dialog
        provider={provider}
        providerTemplates={providerTemplates}
        saving={saving}
        onCancel={onCancel}
        onDelete={onDelete}
        onSave={onSave}
      />
    </SettingsEditorDialog>
  );
}

function ModelDialog({
  defaultProviderId,
  model,
  onCancel,
  onSave,
  providers,
  providerTemplates,
  saving,
}: {
  defaultProviderId?: string;
  model?: ModelSettings;
  onCancel: () => void;
  onSave: (request: SaveModelRequest) => void;
  providers: ProviderSettings[];
  providerTemplates: ProviderTemplate[];
  saving: boolean;
}) {
  const editing = Boolean(model);
  return (
    <SettingsEditorDialog
      ariaLabel={editing ? "Edit model" : "Add model"}
      icon={<Sparkles size={16} aria-hidden="true" />}
      onCancel={onCancel}
      saving={saving}
      subtitle={
        editing
          ? `Update ${model?.name || model?.apiModel || "this model"}.`
          : "Configure a model and assign it to a provider."
      }
      title={editing ? "Edit model" : "Add model"}
    >
      <ModelForm
        dialog
        defaultProviderId={defaultProviderId}
        model={model}
        providers={providers}
        providerTemplates={providerTemplates}
        saving={saving}
        onCancel={onCancel}
        onSave={onSave}
      />
    </SettingsEditorDialog>
  );
}

function ProviderForm({
  dialog = false,
  onCancel,
  onDelete,
  onSave,
  provider,
  providerTemplates,
  saving,
}: {
  dialog?: boolean;
  onCancel: () => void;
  onDelete?: () => void;
  onSave: (request: SaveProviderRequest) => void;
  provider?: ProviderSettings;
  providerTemplates: ProviderTemplate[];
  saving: boolean;
}) {
  const editing = Boolean(provider);
  const [templateId, setTemplateId] = useState("");
  const selectedTemplate = providerTemplates.find((template) => template.id === templateId);
  const [baseUrlTemplateId, setBaseUrlTemplateId] = useState("");
  const selectedBaseUrl = selectedTemplate?.baseUrls.find(
    (baseUrl) => baseUrl.id === baseUrlTemplateId,
  ) ?? selectedTemplate?.baseUrls[0];
  const [importTemplateModels, setImportTemplateModels] = useState(true);
  const [name, setName] = useState(provider?.name ?? "");
  const [iconDataUrl, setIconDataUrl] = useState(provider?.iconDataUrl ?? null);
  const [iconError, setIconError] = useState<string | null>(null);
  const iconFileInputRef = useRef<HTMLInputElement | null>(null);
  const [baseUrl, setBaseUrl] = useState(provider?.baseUrl ?? "");
  const [key, setKey] = useState(provider?.key ?? "");
  const [apiProtocol, setApiProtocol] = useState<ApiProtocol>(
    provider?.apiProtocol ?? "open_ai_chat_completions",
  );

  function selectTemplate(id: string) {
    setTemplateId(id);
    const template = providerTemplates.find((row) => row.id === id);
    if (!template) {
      setBaseUrlTemplateId("");
      return;
    }
    setName(template.name);
    setIconDataUrl(template.iconDataUrl);
    setIconError(null);
    setApiProtocol(template.apiProtocol);
    const firstBaseUrl = template.baseUrls[0];
    if (firstBaseUrl) {
      setBaseUrlTemplateId(firstBaseUrl.id);
      setBaseUrl(firstBaseUrl.baseUrl);
    }
  }

  function selectIconFile(file: File | undefined) {
    if (!file) {
      return;
    }
    if (!["image/png", "image/jpeg", "image/webp"].includes(file.type)) {
      setIconError("Choose a PNG, JPEG, or WebP image.");
      return;
    }
    if (file.size > 128 * 1024) {
      setIconError("Icon must be 128 KiB or smaller.");
      return;
    }
    const reader = new FileReader();
    reader.addEventListener("load", () => {
      if (typeof reader.result === "string") {
        setIconDataUrl(reader.result);
        setIconError(null);
      }
    });
    reader.addEventListener("error", () => setIconError("Could not read the icon file."));
    reader.readAsDataURL(file);
  }

  return (
    <form
      className={dialog ? "flex min-h-0 flex-1 flex-col" : ""}
      onSubmit={(event) => {
        event.preventDefault();
        const templateModels =
          !editing && selectedTemplate && importTemplateModels
            ? selectedTemplate.models.map((model, index) => ({
                name: model.name,
                apiModel: model.apiModel,
                apiProtocol: model.apiProtocol,
                providerId: "",
                isDefault: index === 0,
                maxRetries: model.maxRetries,
                maxContextTokens: model.maxContextTokens,
                maxCompletionTokens: model.maxCompletionTokens,
                maxParallelToolCalls: model.maxParallelToolCalls,
                temperature: model.temperature,
                additionalParamsSchema: model.additionalParamsSchema,
                defaultAdditionalParams: model.defaultAdditionalParams,
                inputModalities: model.inputModalities,
                outputModalities: model.outputModalities,
              }))
            : [];
        onSave({
          id: provider?.id,
          name,
          iconDataUrl,
          baseUrl: selectedBaseUrl?.baseUrl ?? baseUrl,
          key,
          apiProtocol,
          models: templateModels,
        });
      }}
    >
      <div className={dialog ? "min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-3" : "space-y-2"}>
        {!editing ? (
          <>
          <label className="block">
            <div className="text-[11px] uppercase tracking-wide text-zinc-500">Template</div>
            <select
              className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
              value={templateId}
              onChange={(event) => selectTemplate(event.target.value)}
            >
              <option value="">Custom provider</option>
              {providerTemplates.map((template) => (
                <option key={template.id} value={template.id}>
                  {template.name}
                </option>
              ))}
            </select>
          </label>
          {selectedTemplate && selectedTemplate.baseUrls.length > 0 ? (
            <label className="block">
              <div className="text-[11px] uppercase tracking-wide text-zinc-500">Base URL</div>
              <select
                className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
                value={selectedBaseUrl?.id ?? ""}
                onChange={(event) => {
                  const nextId = event.target.value;
                  const next = selectedTemplate.baseUrls.find((row) => row.id === nextId);
                  setBaseUrlTemplateId(nextId);
                  if (next) {
                    setBaseUrl(next.baseUrl);
                  }
                }}
              >
                {selectedTemplate.baseUrls.map((row) => (
                  <option key={row.id} value={row.id}>
                    {row.label}
                  </option>
                ))}
              </select>
              <div className="mt-1 truncate text-[11px] text-zinc-500" title={selectedBaseUrl?.baseUrl}>
                {selectedBaseUrl?.baseUrl}
              </div>
            </label>
          ) : null}
            {selectedTemplate && selectedTemplate.models.length > 0 ? (
              <SettingsCheckbox
                checked={importTemplateModels}
                label={`Import ${selectedTemplate.models.length} template models`}
                onChange={setImportTemplateModels}
              />
            ) : null}
          </>
        ) : null}
        <SettingsInput label="Provider name" value={name} onChange={setName} />
        <div>
          <div className="text-[11px] uppercase tracking-wide text-zinc-500">Icon</div>
          <div className="mt-1 flex items-center gap-2">
            <ProviderIcon iconDataUrl={iconDataUrl} />
            <input
              ref={iconFileInputRef}
              className="sr-only"
              type="file"
              accept="image/png,image/jpeg,image/webp"
              onChange={(event) => {
                selectIconFile(event.target.files?.[0]);
                event.target.value = "";
              }}
            />
            <IconButton
              label="Choose provider icon"
              onClick={() => iconFileInputRef.current?.click()}
            >
              <Image size={13} aria-hidden="true" />
            </IconButton>
            {iconDataUrl ? (
              <IconButton
                label="Use default provider icon"
                onClick={() => {
                  setIconDataUrl(null);
                  setIconError(null);
                }}
              >
                <X size={13} aria-hidden="true" />
              </IconButton>
            ) : null}
          </div>
          {iconError ? <div className="mt-1 text-[11px] text-rose-300">{iconError}</div> : null}
        </div>
        {!selectedTemplate ? (
          <SettingsInput label="Base URL" value={baseUrl} onChange={setBaseUrl} />
        ) : null}
        <label className="block">
          <div className="text-[11px] uppercase tracking-wide text-zinc-500">
            Default API type
          </div>
          <select
            className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
            value={apiProtocol}
            onChange={(event) => setApiProtocol(event.target.value as ApiProtocol)}
          >
            {API_PROTOCOL_OPTIONS.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </label>
        <SettingsInput label="API key" type="password" value={key} onChange={setKey} />
      </div>
      {dialog ? (
        <div className="flex flex-wrap items-center gap-2 border-t border-zinc-800 px-4 py-3">
          {onDelete ? (
            <button
              type="button"
              disabled={saving}
              className="grid size-8 place-items-center rounded border border-rose-500/40 text-rose-200 hover:bg-rose-500/10 disabled:opacity-50"
              title="Delete provider"
              aria-label="Delete provider"
              onClick={onDelete}
            >
              <Trash2 size={14} aria-hidden="true" />
            </button>
          ) : null}
          <div className="min-w-0 flex-1" />
          <button
            type="button"
            disabled={saving}
            className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
            onClick={onCancel}
          >
            Cancel
          </button>
          <button
            type="submit"
            disabled={saving}
            className="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
          >
            {saving ? "Saving..." : editing ? "Save provider" : "Add provider"}
          </button>
        </div>
      ) : (
        <SettingsFormActions
          deleteLabel={onDelete ? "Delete provider" : undefined}
          saving={saving}
          saveLabel="Save provider"
          onCancel={onCancel}
          onDelete={onDelete}
        />
      )}
    </form>
  );
}

type AdditionalParamComponentName =
  | "segmented"
  | "select"
  | "switch"
  | "slider"
  | "number"
  | "text";

type AdditionalParamControlProps = {
  schema: Record<string, unknown>;
  ui: Record<string, unknown>;
  value: unknown;
  onChange: (value: unknown | undefined) => void;
};

type AdditionalParamField = {
  component: AdditionalParamComponentName;
  description?: string;
  label: string;
  path: string[];
  schema: Record<string, unknown>;
  ui: Record<string, unknown>;
};

const ADDITIONAL_PARAM_COMPONENTS: Record<
  AdditionalParamComponentName,
  (props: AdditionalParamControlProps) => ReactNode
> = {
  segmented: AdditionalParamsSegmentedControl,
  select: AdditionalParamsSelectControl,
  switch: AdditionalParamsSwitchControl,
  slider: AdditionalParamsSliderControl,
  number: AdditionalParamsNumberControl,
  text: AdditionalParamsTextControl,
};

function AdditionalParamsEditor({
  schema,
  value,
  onChange,
}: {
  schema: Record<string, unknown>;
  value: Record<string, unknown>;
  onChange: (value: Record<string, unknown>) => void;
}) {
  const fields = useMemo(() => additionalParamsFields(schema), [schema]);

  if (fields.length === 0) {
    return null;
  }

  return (
    <section className="border-t border-zinc-800 pt-3">
      <div className="text-[11px] uppercase tracking-wide text-zinc-500">
        Parameter controls
      </div>
      <div className="mt-2 space-y-3">
        {fields.map((field) => {
          const Component = ADDITIONAL_PARAM_COMPONENTS[field.component];
          const fieldValue = getNestedValue(value, field.path);
          return (
            <div key={field.path.join(".")} className="space-y-1">
              <div className="text-xs text-zinc-300">{field.label}</div>
              {field.description ? (
                <div className="text-[11px] leading-4 text-zinc-500">{field.description}</div>
              ) : null}
              <Component
                schema={field.schema}
                ui={field.ui}
                value={fieldValue}
                onChange={(nextValue) => onChange(setNestedValue(value, field.path, nextValue))}
              />
            </div>
          );
        })}
      </div>
    </section>
  );
}

function AdditionalParamsSegmentedControl({
  schema,
  value,
  onChange,
}: AdditionalParamControlProps) {
  const options = additionalParamEnum(schema);
  if (options.length === 0) {
    return <AdditionalParamsTextControl schema={schema} ui={{}} value={value} onChange={onChange} />;
  }

  return (
    <div className="flex flex-wrap gap-1">
      <AdditionalParamsDefaultButton active={value === undefined} onClick={() => onChange(undefined)} />
      {options.map((option, index) => {
        const active = Object.is(value, option);
        return (
          <button
            key={`${String(option)}-${index}`}
            type="button"
            className={`h-8 min-w-14 rounded px-2 text-xs transition-colors ${
              active
                ? "bg-sky-500 text-white"
                : "bg-zinc-900 text-zinc-300 hover:bg-zinc-800"
            }`}
            aria-pressed={active}
            onClick={() => onChange(option)}
          >
            {formatAdditionalParamOption(option)}
          </button>
        );
      })}
    </div>
  );
}

function AdditionalParamsSelectControl({
  schema,
  value,
  onChange,
}: AdditionalParamControlProps) {
  const options = additionalParamEnum(schema);
  if (options.length === 0) {
    return <AdditionalParamsTextControl schema={schema} ui={{}} value={value} onChange={onChange} />;
  }
  const selectedIndex = options.findIndex((option) => Object.is(option, value));

  return (
    <select
      className="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
      value={selectedIndex >= 0 ? String(selectedIndex) : ""}
      onChange={(event) => {
        const index = Number.parseInt(event.target.value, 10);
        onChange(Number.isInteger(index) && options[index] !== undefined ? options[index] : undefined);
      }}
    >
      <option value="">Default</option>
      {options.map((option, index) => (
        <option key={`${String(option)}-${index}`} value={index}>
          {formatAdditionalParamOption(option)}
        </option>
      ))}
    </select>
  );
}

function AdditionalParamsSwitchControl({
  ui,
  value,
  onChange,
}: AdditionalParamControlProps) {
  const trueValue = ui.trueValue ?? true;
  const falseValue = ui.falseValue ?? false;
  const checked = Object.is(value, trueValue);

  return (
    <div className="flex items-center gap-2">
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        className={`relative h-5 w-9 rounded-full transition-colors ${
          checked ? "bg-sky-500" : "bg-zinc-700"
        }`}
        onClick={() => onChange(checked ? falseValue : trueValue)}
      >
        <span
          className={`absolute top-0.5 size-4 rounded-full bg-white transition-transform ${
            checked ? "translate-x-4" : "translate-x-0.5"
          }`}
        />
      </button>
      <span className="text-xs text-zinc-400">{checked ? "On" : "Off"}</span>
      {value !== undefined ? (
        <AdditionalParamsDefaultButton active={false} onClick={() => onChange(undefined)} />
      ) : null}
    </div>
  );
}

function AdditionalParamsSliderControl({
  schema,
  ui,
  value,
  onChange,
}: AdditionalParamControlProps) {
  const minimum = schemaNumber(schema.minimum);
  const maximum = schemaNumber(schema.maximum);
  if (minimum === undefined || maximum === undefined || minimum >= maximum) {
    return <AdditionalParamsNumberControl schema={schema} ui={ui} value={value} onChange={onChange} />;
  }
  const step = schemaNumber(schema.multipleOf) ?? 1;
  const schemaDefault = schemaNumber(schema.default);
  const selectedValue = typeof value === "number" ? value : schemaDefault ?? minimum;

  return (
    <div className="flex items-center gap-2">
      <input
        className="h-5 min-w-0 flex-1 accent-sky-500"
        type="range"
        min={minimum}
        max={maximum}
        step={step > 0 ? step : 1}
        value={selectedValue}
        onChange={(event) => onChange(Number(event.target.value))}
      />
      <span className="min-w-12 text-right font-mono text-xs text-zinc-400">
        {value === undefined ? "Default" : selectedValue}
      </span>
      {value !== undefined ? (
        <AdditionalParamsDefaultButton active={false} onClick={() => onChange(undefined)} />
      ) : null}
    </div>
  );
}

function AdditionalParamsNumberControl({
  schema,
  value,
  onChange,
}: AdditionalParamControlProps) {
  const minimum = schemaNumber(schema.minimum);
  const maximum = schemaNumber(schema.maximum);
  const step = schemaNumber(schema.multipleOf);

  return (
    <input
      className="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
      type="number"
      min={minimum}
      max={maximum}
      step={step}
      placeholder="Default"
      value={typeof value === "number" ? String(value) : ""}
      onChange={(event) => {
        const nextValue = event.target.value.trim();
        if (!nextValue) {
          onChange(undefined);
          return;
        }
        const parsed = Number(nextValue);
        if (Number.isFinite(parsed)) {
          onChange(parsed);
        }
      }}
    />
  );
}

function AdditionalParamsTextControl({
  ui,
  value,
  onChange,
}: AdditionalParamControlProps) {
  return (
    <input
      className="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
      placeholder={asString(ui.placeholder) ?? "Default"}
      value={typeof value === "string" ? value : ""}
      onChange={(event) => onChange(event.target.value || undefined)}
    />
  );
}

function AdditionalParamsDefaultButton({
  active,
  onClick,
}: {
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      className={`h-8 rounded px-2 text-xs transition-colors ${
        active ? "bg-sky-500 text-white" : "bg-zinc-900 text-zinc-400 hover:bg-zinc-800"
      }`}
      aria-pressed={active}
      onClick={onClick}
    >
      Default
    </button>
  );
}

function additionalParamsFields(schema: Record<string, unknown>): AdditionalParamField[] {
  const fields: AdditionalParamField[] = [];

  function visit(node: Record<string, unknown>, path: string[]) {
    const properties = schemaProperties(node);
    if (properties.length > 0) {
      for (const [key, child] of properties) {
        visit(child, [...path, key]);
      }
      return;
    }
    if (path.length === 0) {
      return;
    }

    const ui = isRecord(node["x-ui"]) ? node["x-ui"] : {};
    const component = resolveAdditionalParamComponent(node, ui);
    if (!component) {
      return;
    }
    fields.push({
      component,
      description: asString(ui.description) ?? asString(node.description),
      label: asString(ui.label) ?? asString(node.title) ?? formatAdditionalParamLabel(path.at(-1) ?? ""),
      path,
      schema: node,
      ui,
    });
  }

  visit(schema, []);
  return fields;
}

function schemaProperties(schema: Record<string, unknown>): Array<[string, Record<string, unknown>]> {
  if (!isRecord(schema.properties)) {
    return [];
  }
  const properties: Array<[string, Record<string, unknown>]> = [];
  for (const [key, value] of Object.entries(schema.properties)) {
    if (isRecord(value)) {
      properties.push([key, value]);
    }
  }
  return properties.sort(([, left], [, right]) => additionalParamOrder(left) - additionalParamOrder(right));
}

function resolveAdditionalParamComponent(
  schema: Record<string, unknown>,
  ui: Record<string, unknown>,
): AdditionalParamComponentName | null {
  const configured = asString(ui.component);
  if (
    configured === "segmented" ||
    configured === "select" ||
    configured === "switch" ||
    configured === "slider" ||
    configured === "number" ||
    configured === "text"
  ) {
    return configured;
  }
  if (additionalParamEnum(schema).length > 0) {
    return "select";
  }
  switch (schema.type) {
    case "boolean":
      return "switch";
    case "number":
    case "integer":
      return "number";
    case "string":
      return "text";
    default:
      return null;
  }
}

function additionalParamEnum(schema: Record<string, unknown>): Array<string | number | boolean> {
  if (!Array.isArray(schema.enum)) {
    return [];
  }
  return schema.enum.filter(
    (value): value is string | number | boolean =>
      typeof value === "string" || typeof value === "number" || typeof value === "boolean",
  );
}

function additionalParamOrder(schema: Record<string, unknown>): number {
  const ui = isRecord(schema["x-ui"]) ? schema["x-ui"] : null;
  return schemaNumber(ui?.order) ?? 0;
}

function getNestedValue(value: Record<string, unknown>, path: string[]): unknown {
  let current: unknown = value;
  for (const key of path) {
    if (!isRecord(current)) {
      return undefined;
    }
    current = current[key];
  }
  return current;
}

function setNestedValue(
  value: Record<string, unknown>,
  path: string[],
  nextValue: unknown | undefined,
): Record<string, unknown> {
  function update(current: Record<string, unknown>, index: number): Record<string, unknown> {
    const key = path[index];
    const next = { ...current };
    if (index === path.length - 1) {
      if (nextValue === undefined) {
        delete next[key];
      } else {
        next[key] = nextValue;
      }
      return next;
    }

    const nested = update(isRecord(current[key]) ? current[key] : {}, index + 1);
    if (nextValue === undefined && Object.keys(nested).length === 0) {
      delete next[key];
    } else {
      next[key] = nested;
    }
    return next;
  }

  return path.length > 0 ? update(value, 0) : value;
}

function formatAdditionalParamOption(value: string | number | boolean): string {
  return typeof value === "boolean" ? (value ? "On" : "Off") : String(value);
}

function formatAdditionalParamLabel(value: string): string {
  return value
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (character) => character.toUpperCase());
}

function schemaNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

function saveModelRequestFromSettings(
  model: ModelSettings,
  defaultAdditionalParams: Record<string, unknown> = model.defaultAdditionalParams,
): SaveModelRequest {
  return {
    id: model.id,
    providerId: model.providerId,
    name: model.name,
    apiModel: model.apiModel,
    apiProtocol: model.apiProtocol,
    isDefault: model.isDefault,
    maxRetries: model.maxRetries,
    maxContextTokens: model.maxContextTokens,
    maxCompletionTokens: model.maxCompletionTokens,
    maxParallelToolCalls: model.maxParallelToolCalls,
    temperature: model.temperature,
    additionalParamsSchema: model.additionalParamsSchema,
    defaultAdditionalParams,
    inputModalities: model.inputModalities,
    outputModalities: model.outputModalities,
  };
}

function parseAdditionalParamsObject(
  text: string,
): { value: Record<string, unknown> } | { error: string } {
  try {
    const value: unknown = JSON.parse(text);
    if (!isRecord(value)) {
      return { error: "Must be a JSON object." };
    }
    return { value };
  } catch {
    return { error: "Must be valid JSON." };
  }
}

function ModelForm({
  defaultProviderId,
  dialog = false,
  model,
  onCancel,
  onDelete,
  onSave,
  providers,
  providerTemplates,
  saving,
}: {
  defaultProviderId?: string;
  dialog?: boolean;
  model?: ModelSettings;
  onCancel: () => void;
  onDelete?: () => void;
  onSave: (request: SaveModelRequest) => void;
  providers: ProviderSettings[];
  providerTemplates: ProviderTemplate[];
  saving: boolean;
}) {
  const initialProviderId =
    model?.providerId ?? defaultProviderId ?? providers[0]?.id ?? "";
  const [providerId, setProviderId] = useState(initialProviderId);
  const [name, setName] = useState(model?.name ?? "");
  const [apiModel, setApiModel] = useState(model?.apiModel ?? "");
  const [apiProtocol, setApiProtocol] = useState<ApiProtocol>(
    model?.apiProtocol ??
      providers.find((provider) => provider.id === initialProviderId)?.apiProtocol ??
      "open_ai_chat_completions",
  );
  const [isDefault, setIsDefault] = useState(model?.isDefault ?? providers.length === 1);
  const [maxRetries, setMaxRetries] = useState(String(model?.maxRetries ?? 2));
  const [maxContextTokens, setMaxContextTokens] = useState(formatTokenLimitInput(model?.maxContextTokens));
  const [maxCompletionTokens, setMaxCompletionTokens] = useState(formatTokenLimitInput(model?.maxCompletionTokens));
  const [maxParallelToolCalls, setMaxParallelToolCalls] = useState(
    model?.maxParallelToolCalls != null && model.maxParallelToolCalls > 0
      ? String(model.maxParallelToolCalls)
      : "",
  );
  const [temperature, setTemperature] = useState(
    model?.temperature != null && model.temperature > 0 ? String(model.temperature) : "",
  );
  const [inputModalities, setInputModalities] = useState(model?.inputModalities ?? ["text"]);
  const [outputModalities, setOutputModalities] = useState(model?.outputModalities ?? ["text"]);
  const [additionalParamsSchema, setAdditionalParamsSchema] = useState(
    model?.additionalParamsSchema ?? {},
  );
  const [defaultAdditionalParams, setDefaultAdditionalParams] = useState(
    () => model?.defaultAdditionalParams ?? {},
  );
  const [additionalParamsSchemaJson, setAdditionalParamsSchemaJson] = useState(() =>
    stringifyJson(model?.additionalParamsSchema ?? {}),
  );
  const [defaultAdditionalParamsJson, setDefaultAdditionalParamsJson] = useState(() =>
    stringifyJson(model?.defaultAdditionalParams ?? {}),
  );
  const [additionalParamsSchemaError, setAdditionalParamsSchemaError] = useState<string | null>(
    null,
  );
  const [defaultAdditionalParamsError, setDefaultAdditionalParamsError] = useState<string | null>(
    null,
  );
  const [modelTemplateId, setModelTemplateId] = useState("");
  const modelTemplates = useMemo(
    () =>
      providerTemplates.flatMap((providerTemplate) =>
        providerTemplate.models.map((template, index) => ({
          id: `${providerTemplate.id}:${index}`,
          label: `${providerTemplate.name} · ${template.name || template.apiModel}`,
          template,
        })),
      ),
    [providerTemplates],
  );

  function applyModelTemplate(id: string) {
    setModelTemplateId(id);
    const selection = modelTemplates.find((item) => item.id === id);
    if (!selection) {
      return;
    }
    const template = selection.template;
    setName(template.name);
    setApiModel(template.apiModel);
    setApiProtocol(template.apiProtocol);
    setMaxRetries(String(template.maxRetries));
    setMaxContextTokens(formatTokenLimitInput(template.maxContextTokens));
    setMaxCompletionTokens(formatTokenLimitInput(template.maxCompletionTokens));
    setMaxParallelToolCalls(String(template.maxParallelToolCalls));
    setTemperature(template.temperature > 0 ? String(template.temperature) : "");
    setAdditionalParamsSchema(template.additionalParamsSchema);
    const templateDefaults = template.defaultAdditionalParams;
    setDefaultAdditionalParams(templateDefaults);
    setAdditionalParamsSchemaJson(stringifyJson(template.additionalParamsSchema));
    setDefaultAdditionalParamsJson(stringifyJson(templateDefaults));
    setAdditionalParamsSchemaError(null);
    setDefaultAdditionalParamsError(null);
    setInputModalities(template.inputModalities);
    setOutputModalities(template.outputModalities);
  }

  function updateAdditionalParamsSchemaJson(value: string) {
    setAdditionalParamsSchemaJson(value);
    const parsed = parseAdditionalParamsObject(value);
    if ("error" in parsed) {
      setAdditionalParamsSchemaError(parsed.error);
      return;
    }
    setAdditionalParamsSchema(parsed.value);
    setAdditionalParamsSchemaError(null);
  }

  function updateDefaultAdditionalParamsJson(value: string) {
    setDefaultAdditionalParamsJson(value);
    const parsed = parseAdditionalParamsObject(value);
    if ("error" in parsed) {
      setDefaultAdditionalParamsError(parsed.error);
      return;
    }
    setDefaultAdditionalParams(parsed.value);
    setDefaultAdditionalParamsError(null);
  }

  return (
    <form
      className={dialog ? "flex min-h-0 flex-1 flex-col" : ""}
      onSubmit={(event) => {
        event.preventDefault();
        const schema = parseAdditionalParamsObject(additionalParamsSchemaJson);
        const defaults = parseAdditionalParamsObject(defaultAdditionalParamsJson);
        if ("error" in schema || "error" in defaults) {
          setAdditionalParamsSchemaError("error" in schema ? schema.error : null);
          setDefaultAdditionalParamsError("error" in defaults ? defaults.error : null);
          return;
        }
        onSave({
          id: model?.id,
          providerId,
          name,
          apiModel,
          apiProtocol,
          isDefault,
          maxRetries: parseNonNegativeInt(maxRetries),
          maxContextTokens: parseOptionalPositiveInt(maxContextTokens),
          maxCompletionTokens: parseOptionalPositiveInt(maxCompletionTokens),
          maxParallelToolCalls: parseOptionalNonNegativeInt(maxParallelToolCalls),
          temperature: parseOptionalFloat(temperature),
          additionalParamsSchema: schema.value,
          defaultAdditionalParams: defaults.value,
          inputModalities,
          outputModalities,
        });
      }}
    >
      <div className={dialog ? "min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-3" : "space-y-2"}>
        {!model && modelTemplates.length > 0 ? (
          <label className="block">
            <div className="text-[11px] uppercase tracking-wide text-zinc-500">Model template</div>
            <select
              className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
              value={modelTemplateId}
              onChange={(event) => applyModelTemplate(event.target.value)}
            >
              <option value="">Custom model</option>
              {modelTemplates.map((template) => (
                <option key={template.id} value={template.id}>
                  {template.label}
                </option>
              ))}
            </select>
          </label>
        ) : null}
        <label className="block">
        <div className="text-[11px] uppercase tracking-wide text-zinc-500">Provider</div>
        <select
          className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          value={providerId}
          onChange={(event) => {
            const nextProviderId = event.target.value;
            setProviderId(nextProviderId);
            const nextProvider = providers.find((provider) => provider.id === nextProviderId);
            if (nextProvider) {
              setApiProtocol(nextProvider.apiProtocol);
            }
          }}
        >
          {providers.map((provider) => (
            <option key={provider.id} value={provider.id}>
              {provider.name || provider.baseUrl}
            </option>
          ))}
        </select>
        </label>
        <SettingsInput label="Display name" value={name} onChange={setName} />
        <SettingsInput label="API model" value={apiModel} onChange={setApiModel} />
        <label className="block">
          <div className="text-[11px] uppercase tracking-wide text-zinc-500">API protocol</div>
          <select
            className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
            value={apiProtocol}
            onChange={(event) => setApiProtocol(event.target.value as ApiProtocol)}
          >
            {API_PROTOCOL_OPTIONS.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </label>
        <SettingsInput label="Max retries" value={maxRetries} onChange={setMaxRetries} />
        <div className="grid grid-cols-1 gap-2 min-[420px]:grid-cols-2">
          <SettingsInput
            label="Max parallel tool calls"
            placeholder="default 16 · 0 or 1 disables parallel calls"
            value={maxParallelToolCalls}
            onChange={setMaxParallelToolCalls}
          />
          <SettingsInput
            label="Temperature"
            placeholder="0.7"
            value={temperature}
            onChange={setTemperature}
          />
        </div>
        <div className="grid grid-cols-1 gap-2 min-[420px]:grid-cols-2">
          <SettingsInput
            label="Max context tokens"
            placeholder="auto"
            value={maxContextTokens}
            onChange={setMaxContextTokens}
          />
          <SettingsInput
            label="Max completion tokens"
            placeholder="auto"
            value={maxCompletionTokens}
            onChange={setMaxCompletionTokens}
          />
        </div>
        <ModalitySelector label="Input modalities" value={inputModalities} onChange={setInputModalities} />
        <ModalitySelector label="Output modalities" value={outputModalities} onChange={setOutputModalities} />
        <section className="space-y-2 border-t border-zinc-800 pt-3">
          <div className="text-[11px] uppercase tracking-wide text-zinc-500">
            Additional parameters
          </div>
          <SettingsTextarea
            label="Additional parameters schema (JSON)"
            value={additionalParamsSchemaJson}
            onChange={updateAdditionalParamsSchemaJson}
          />
          {additionalParamsSchemaError ? (
            <div className="text-[11px] text-rose-300">{additionalParamsSchemaError}</div>
          ) : null}
          <SettingsTextarea
            label="Default additional parameters (JSON)"
            value={defaultAdditionalParamsJson}
            onChange={updateDefaultAdditionalParamsJson}
          />
          {defaultAdditionalParamsError ? (
            <div className="text-[11px] text-rose-300">{defaultAdditionalParamsError}</div>
          ) : null}
        </section>
        <AdditionalParamsEditor
          schema={additionalParamsSchema}
          value={defaultAdditionalParams}
          onChange={(value) => {
            setDefaultAdditionalParams(value);
            setDefaultAdditionalParamsJson(stringifyJson(value));
            setDefaultAdditionalParamsError(null);
          }}
        />
        <SettingsCheckbox
          checked={isDefault}
          label="Set as default model"
          onChange={setIsDefault}
        />
      </div>
      {dialog ? (
        <div className="flex flex-wrap items-center gap-2 border-t border-zinc-800 px-4 py-3">
          {onDelete ? (
            <button
              type="button"
              disabled={saving}
              className="grid size-8 place-items-center rounded border border-rose-500/40 text-rose-200 hover:bg-rose-500/10 disabled:opacity-50"
              title="Delete model"
              aria-label="Delete model"
              onClick={onDelete}
            >
              <Trash2 size={14} aria-hidden="true" />
            </button>
          ) : null}
          <div className="min-w-0 flex-1" />
          <button
            type="button"
            disabled={saving}
            className="rounded px-3 py-1.5 text-xs text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
            onClick={onCancel}
          >
            Cancel
          </button>
          <button
            type="submit"
            disabled={saving}
            className="rounded bg-sky-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-sky-400 disabled:opacity-50"
          >
            {saving ? "Saving..." : model ? "Save model" : "Add model"}
          </button>
        </div>
      ) : (
        <SettingsFormActions
          deleteLabel={onDelete ? "Delete model" : undefined}
          saving={saving}
          saveLabel="Save model"
          onCancel={onCancel}
          onDelete={onDelete}
        />
      )}
    </form>
  );
}

function ModalitySelector({
  label,
  onChange,
  value,
}: {
  label: string;
  onChange: (value: string[]) => void;
  value: string[];
}) {
  return (
    <div>
      <div className="mb-1 text-[11px] uppercase tracking-wide text-zinc-500">{label}</div>
      <div className="grid grid-cols-2 gap-1">
        {["text", "image", "audio", "video"].map((modality) => {
          const checked = value.includes(modality);
          return (
            <div
              key={modality}
              className="flex h-8 items-center gap-2 rounded border border-zinc-800 px-2 text-xs text-zinc-300"
            >
              <SettingsCheckbox
                checked={checked}
                label={modality}
                onChange={(nextChecked) => {
                  if (nextChecked) {
                    onChange([...value, modality]);
                  } else {
                    onChange(value.filter((item) => item !== modality));
                  }
                }}
              />
            </div>
          );
        })}
      </div>
    </div>
  );
}

function SettingsFormActions({
  deleteLabel,
  onCancel,
  onDelete,
  saveLabel,
  saving,
}: {
  deleteLabel?: string;
  onCancel: () => void;
  onDelete?: () => void;
  saveLabel: string;
  saving: boolean;
}) {
  return (
    <div className="flex items-center gap-2 pt-1">
      {onDelete ? (
        <button
          type="button"
          className="grid size-8 place-items-center rounded border border-rose-500/40 text-rose-200 hover:bg-rose-500/10 disabled:opacity-60"
          disabled={saving}
          title={deleteLabel}
          aria-label={deleteLabel}
          onClick={onDelete}
        >
          <Trash2 size={14} aria-hidden="true" />
        </button>
      ) : null}
      <div className="min-w-0 flex-1" />
      <button
        type="button"
        className="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-60"
        disabled={saving}
        title="Cancel"
        aria-label="Cancel"
        onClick={onCancel}
      >
        <X size={14} aria-hidden="true" />
      </button>
      <button
        type="submit"
        className="grid size-8 place-items-center rounded border border-sky-500/40 bg-sky-500/10 text-sky-100 hover:bg-sky-500/20 disabled:opacity-60"
        disabled={saving}
        title={saving ? `Saving ${saveLabel.toLowerCase()}` : saveLabel}
        aria-label={saving ? `Saving ${saveLabel.toLowerCase()}` : saveLabel}
      >
        {saving ? (
          <LoaderCircle size={14} className="animate-spin" aria-hidden="true" />
        ) : (
          <Save size={14} aria-hidden="true" />
        )}
      </button>
    </div>
  );
}

function DesktopSettingsEditor({
  overview,
  saveDesktopSettings,
}: {
  overview: SettingsOverview;
  saveDesktopSettings: (request: SaveDesktopSettingsRequest) => Promise<void>;
}) {
  const savedSettings: SaveDesktopSettingsRequest = {
    dataHome: overview.dataHome,
    globalStopHotkey: overview.globalStopHotkey,
    logDirectory: overview.logDirectory,
    sessionPageSize: overview.sessionPageSize,
    workspaceOpeners: overview.workspaceOpeners,
  };
  const [draft, setDraft] = useAutoSavingSettings(
    savedSettings,
    saveDesktopSettings,
    400,
  );

  function updateDraft(patch: Partial<SaveDesktopSettingsRequest>) {
    setDraft((current) => ({ ...current, ...patch }));
  }

  return (
    <div className="desktop-settings-layout">
      <DesktopSettingsGroup title="Storage">
        <div className="settings-list">
          <SettingsPreferenceRow
            title="Data home"
            description="Location used for sessions, configuration, and local application data."
          >
            <SettingsDirectoryInput
              hideLabel
              label="Data home"
              resolvedPath={overview.dataHomeResolved}
              value={draft.dataHome}
              onChange={(dataHome) => updateDraft({ dataHome })}
            />
          </SettingsPreferenceRow>
          <SettingsPreferenceRow
            title="Log directory"
            description="Directory where Sidecar and agent runtime logs are written."
          >
            <SettingsDirectoryInput
              hideLabel
              label="Log directory"
              resolvedPath={overview.logDirectoryResolved}
              value={draft.logDirectory}
              onChange={(logDirectory) => updateDraft({ logDirectory })}
            />
          </SettingsPreferenceRow>
        </div>
      </DesktopSettingsGroup>

      <DesktopSettingsGroup title="Hotkeys">
        <div className="settings-list">
          <SettingsPreferenceRow
            title="Global stop hotkey"
            description="System-wide shortcut used to interrupt the active agent run."
          >
            <SettingsInput
              hideLabel
              label="Global stop hotkey"
              value={draft.globalStopHotkey}
              onChange={(globalStopHotkey) => updateDraft({ globalStopHotkey })}
            />
          </SettingsPreferenceRow>
        </div>
      </DesktopSettingsGroup>

      <DesktopSettingsGroup title="Page">
        <div className="settings-list">
          <SettingsPreferenceRow
            title="Sessions per project batch"
            description="Number of sessions loaded at a time inside each project on the home screen."
          >
            <select
              className="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
              aria-label="Sessions per project batch"
              value={draft.sessionPageSize}
              onChange={(event) => updateDraft({ sessionPageSize: Number(event.target.value) })}
            >
              <option value={10}>10</option>
              <option value={20}>20</option>
              <option value={50}>50</option>
            </select>
          </SettingsPreferenceRow>
        </div>
      </DesktopSettingsGroup>

      <DesktopSettingsGroup title="Regular">
        <WorkspaceOpenersEditor
          value={draft.workspaceOpeners}
          onChange={(workspaceOpeners) => updateDraft({ workspaceOpeners })}
        />
      </DesktopSettingsGroup>
    </div>
  );
}

function DesktopSettingsGroup({
  children,
  title,
}: {
  children: ReactNode;
  title: string;
}) {
  return (
    <section className="desktop-settings-group" aria-labelledby={`desktop-settings-${title.toLowerCase()}`}>
      <h2
        id={`desktop-settings-${title.toLowerCase()}`}
        className="desktop-settings-group-title"
      >
        {title}
      </h2>
      <div className="settings-panel">{children}</div>
    </section>
  );
}

function WorkspaceOpenersEditor({
  onChange,
  value,
}: {
  onChange: (value: WorkspaceOpenersSettings) => void;
  value: WorkspaceOpenersSettings;
}) {
  const [editor, setEditor] = useState<{
    index: number | null;
    item: WorkspaceOpenerSettings;
  } | null>(null);
  const [editorError, setEditorError] = useState("");
  const [deleteConfirm, setDeleteConfirm] = useState(false);
  const enabledItems = value.items.filter((item) => item.enabled);

  function updateItem(index: number, patch: Partial<WorkspaceOpenerSettings>) {
    const previous = value.items[index];
    const items = value.items.map((item, itemIndex) =>
      itemIndex === index ? { ...item, ...patch } : item,
    );
    let defaultId = value.defaultId;
    if (patch.id != null && previous.id === defaultId) {
      defaultId = patch.id;
    }
    if (patch.enabled === false && previous.id === defaultId) {
      defaultId = items.find((item) => item.enabled)?.id ?? defaultId;
    }
    onChange({ defaultId, items });
  }

  function deleteItem(index: number) {
    const removed = value.items[index];
    const items = value.items.filter((_item, itemIndex) => itemIndex !== index);
    const defaultId =
      removed.id === value.defaultId
        ? items.find((item) => item.enabled)?.id ?? items[0]?.id ?? ""
        : value.defaultId;
    onChange({ defaultId, items });
  }

  function openNewEditor() {
    const id = `custom-${Date.now().toString(36)}`;
    setEditor({
      index: null,
      item: {
        id,
        label: "New opener",
        kind: "command",
        command: "",
        args: ["{workspace}"],
        icon: "app",
        enabled: true,
      },
    });
    setEditorError("");
    setDeleteConfirm(false);
  }

  function openItemEditor(index: number) {
    const item = value.items[index];
    setEditor({ index, item: { ...item, args: [...item.args] } });
    setEditorError("");
    setDeleteConfirm(false);
  }

  function closeEditor() {
    setEditor(null);
    setEditorError("");
    setDeleteConfirm(false);
  }

  function applyEditor() {
    if (!editor) {
      return;
    }
    const item = {
      ...editor.item,
      id: editor.item.id.trim(),
      label: editor.item.label.trim(),
      command: editor.item.command.trim(),
    };
    if (!item.id) {
      setEditorError("Opener ID is required.");
      return;
    }
    if (!item.label) {
      setEditorError("Display name is required.");
      return;
    }
    if (item.kind === "command" && !item.command) {
      setEditorError("Command is required for a command opener.");
      return;
    }
    if (
      value.items.some(
        (existing, index) => index !== editor.index && existing.id.trim() === item.id,
      )
    ) {
      setEditorError(`Another opener already uses the ID “${item.id}”.`);
      return;
    }

    const previous = editor.index == null ? null : value.items[editor.index];
    const items =
      editor.index == null
        ? [...value.items, item]
        : value.items.map((existing, index) => (index === editor.index ? item : existing));
    const firstEnabled = items.find((existing) => existing.enabled);
    if (!firstEnabled) {
      setEditorError("At least one workspace opener must remain enabled.");
      return;
    }
    let defaultId = value.defaultId;
    if (!defaultId) {
      defaultId = firstEnabled.id;
    } else if (previous?.id === defaultId) {
      defaultId = item.enabled ? item.id : firstEnabled.id;
    } else if (!items.some((existing) => existing.enabled && existing.id === defaultId)) {
      defaultId = firstEnabled.id;
    }
    onChange({ defaultId, items });
    closeEditor();
  }

  return (
    <div className="workspace-openers-editor">
      <div className="workspace-openers-header">
        <div className="min-w-0 flex-1">
          <div className="settings-preference-title">
            Workspace openers
          </div>
          <div className="settings-preference-description">
            Choose a default or edit how applications open the current workspace.
          </div>
        </div>
        <button
          type="button"
          className="workspace-opener-add-button"
          title="Add workspace opener"
          aria-label="Add workspace opener"
          onClick={openNewEditor}
        >
          <span>Add workspace opener</span>
          <Plus size={14} aria-hidden="true" />
        </button>
      </div>

      <div className="workspace-opener-list">
        {value.items.map((item, index) => (
          <div
            key={`${item.id}:${index}`}
            className="workspace-opener-row group"
          >
            <span className="workspace-opener-icon">
              <WorkspaceOpenerIcon icon={item.icon} size={15} />
            </span>
            <button
              type="button"
              className="workspace-opener-name"
              title={`${item.label || item.id} - ${workspaceOpenerSummary(item)}`}
              onClick={() => openItemEditor(index)}
            >
              {item.label || item.id}
            </button>
            <button
              type="button"
              className={
                item.id === value.defaultId
                  ? "workspace-opener-default is-default"
                  : "workspace-opener-default"
              }
              title={item.id === value.defaultId ? "Default opener" : "Set as default opener"}
              aria-label={item.id === value.defaultId ? "Default opener" : "Set as default opener"}
              disabled={!item.enabled}
              onClick={() => onChange({ ...value, defaultId: item.id })}
            >
              <Star
                size={13}
                fill={item.id === value.defaultId ? "currentColor" : "none"}
                aria-hidden="true"
              />
              {item.id === value.defaultId ? <span>Default</span> : null}
            </button>
            <button
              type="button"
              role="switch"
              aria-checked={item.enabled}
              aria-label={`${item.enabled ? "Disable" : "Enable"} ${item.label}`}
              title={item.enabled ? "Enabled" : "Disabled"}
              disabled={item.enabled && enabledItems.length === 1}
              className={
                item.enabled
                  ? "workspace-opener-switch is-enabled"
                  : "workspace-opener-switch"
              }
              onClick={() => updateItem(index, { enabled: !item.enabled })}
            >
              <span />
            </button>
            <button
              type="button"
              className="workspace-opener-edit-button"
              title="Edit opener"
              aria-label={`Edit ${item.label}`}
              onClick={() => openItemEditor(index)}
            >
              <Edit3 size={13} aria-hidden="true" />
            </button>
          </div>
        ))}
      </div>

      {editor ? (
        <WorkspaceOpenerEditorDialog
          editor={editor}
          error={editorError}
          deleteConfirm={deleteConfirm}
          canDelete={
            editor.index != null &&
            value.items.length > 1 &&
            !(value.items[editor.index]?.enabled && enabledItems.length === 1)
          }
          onCancel={closeEditor}
          onChange={(item) => {
            setEditor({ ...editor, item });
            setEditorError("");
            setDeleteConfirm(false);
          }}
          onDelete={() => {
            if (editor.index == null) {
              return;
            }
            if (!deleteConfirm) {
              setDeleteConfirm(true);
              return;
            }
            deleteItem(editor.index);
            closeEditor();
          }}
          onSave={applyEditor}
        />
      ) : null}
    </div>
  );
}

function workspaceOpenerSummary(item: WorkspaceOpenerSettings): string {
  if (item.kind === "fileManager") {
    return "File manager";
  }
  return item.command || "Command not configured";
}

function WorkspaceCommandInput({
  onChange,
  value,
}: {
  onChange: (value: string) => void;
  value: string;
}) {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const insertionRangeRef = useRef<{ start: number; end: number } | null>(null);

  function captureInsertionRange() {
    const input = inputRef.current;
    insertionRangeRef.current =
      input && document.activeElement === input
        ? {
            start: input.selectionStart ?? value.length,
            end: input.selectionEnd ?? input.selectionStart ?? value.length,
          }
        : null;
  }

  async function chooseExecutable() {
    const selected = await open({
      directory: false,
      multiple: false,
      title: "Select command executable",
    });
    if (typeof selected !== "string") {
      insertionRangeRef.current = null;
      return;
    }

    let path = selected;
    try {
      path = await invoke<string>("normalize_config_path", {
        request: { path: selected },
      });
    } catch {
      // An absolute selected path remains valid if normalization is unavailable.
    }

    const result = insertWorkspaceCommandPath(value, path, insertionRangeRef.current);
    insertionRangeRef.current = null;
    onChange(result.value);
    window.requestAnimationFrame(() => {
      const input = inputRef.current;
      input?.focus();
      input?.setSelectionRange(result.caret, result.caret);
    });
  }

  return (
    <label className="block">
      <div className="text-[11px] uppercase tracking-wide text-zinc-500">Command</div>
      <div className="mt-1 grid grid-cols-[minmax(0,1fr)_auto] gap-2">
        <input
          ref={inputRef}
          className="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          placeholder="Executable name or ${exe_dir}/path/to/app"
          value={value}
          onChange={(event) => onChange(event.target.value)}
        />
        <button
          type="button"
          className="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
          title="Select command executable"
          aria-label="Select command executable"
          onPointerDown={captureInsertionRange}
          onClick={() => void chooseExecutable()}
        >
          <FolderOpen size={14} aria-hidden="true" />
        </button>
      </div>
    </label>
  );
}

function WorkspaceOpenerIconPicker({
  onChange,
  value,
}: {
  onChange: (value: string) => void;
  value: string;
}) {
  const [open, setOpen] = useState(false);
  const pickerRef = useRef<HTMLDivElement | null>(null);
  const customIcons = useWorkspaceIconCatalog();
  const selected =
    BUILTIN_WORKSPACE_ICONS.find((entry) => entry.value === value) ??
    customIcons.find((entry) => entry.value === value);

  useEffect(() => {
    if (!open) {
      return;
    }
    function closeOnOutsidePointer(event: PointerEvent) {
      if (event.target instanceof Node && !pickerRef.current?.contains(event.target)) {
        setOpen(false);
      }
    }
    window.addEventListener("pointerdown", closeOnOutsidePointer);
    return () => window.removeEventListener("pointerdown", closeOnOutsidePointer);
  }, [open]);

  return (
    <div ref={pickerRef} className="workspace-icon-picker">
      <button
        type="button"
        className="workspace-icon-picker-trigger"
        aria-haspopup="listbox"
        aria-expanded={open}
        onClick={() => setOpen((current) => !current)}
      >
        <span className="workspace-icon-picker-preview">
          <WorkspaceOpenerIcon icon={value} size={20} />
        </span>
        <span className="min-w-0 flex-1 truncate text-left">
          {selected?.label ?? "Application"}
        </span>
        <ChevronDown size={14} aria-hidden="true" />
      </button>
      {open ? (
        <div className="workspace-icon-picker-options" role="listbox" aria-label="Icon">
          {[...BUILTIN_WORKSPACE_ICONS, ...customIcons].map((entry) => (
            <button
              key={entry.value}
              type="button"
              role="option"
              aria-selected={entry.value === value}
              className={
                entry.value === value
                  ? "workspace-icon-picker-option is-selected"
                  : "workspace-icon-picker-option"
              }
              title={entry.label}
              onClick={() => {
                onChange(entry.value);
                setOpen(false);
              }}
            >
              <span className="workspace-icon-picker-option-preview">
                <WorkspaceOpenerIcon icon={entry.value} size={18} />
              </span>
              <span className="truncate">{entry.label}</span>
              {entry.value === value ? <Check size={13} aria-hidden="true" /> : null}
            </button>
          ))}
        </div>
      ) : null}
    </div>
  );
}

function WorkspaceOpenerEditorDialog({
  canDelete,
  deleteConfirm,
  editor,
  error,
  onCancel,
  onChange,
  onDelete,
  onSave,
}: {
  canDelete: boolean;
  deleteConfirm: boolean;
  editor: { index: number | null; item: WorkspaceOpenerSettings };
  error: string;
  onCancel: () => void;
  onChange: (item: WorkspaceOpenerSettings) => void;
  onDelete: () => void;
  onSave: () => void;
}) {
  const item = editor.item;
  const [iconBusy, setIconBusy] = useState<"command" | "file" | null>(null);
  const [iconError, setIconError] = useState("");

  async function acquireIcon(source: "command" | "file", value: string) {
    setIconBusy(source);
    setIconError("");
    try {
      const entry = await invoke<WorkspaceIconCatalogEntry>("acquire_workspace_opener_icon", {
        request: { source, value },
      });
      rememberWorkspaceIcon(entry);
      onChange({ ...item, icon: entry.value });
    } catch (acquireError) {
      setIconError(errorMessage(acquireError));
    } finally {
      setIconBusy(null);
    }
  }

  async function chooseIconFile() {
    const selected = await open({
      directory: false,
      multiple: false,
      title: "Import workspace opener icon",
      filters: [
        {
          name: "Applications and icons",
          extensions: ["exe", "dll", "ico", "png", "jpg", "jpeg", "webp"],
        },
      ],
    });
    if (typeof selected === "string") {
      await acquireIcon("file", selected);
    }
  }

  useEffect(() => {
    function closeOnEscape(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        onCancel();
      }
    }
    window.addEventListener("keydown", closeOnEscape);
    return () => window.removeEventListener("keydown", closeOnEscape);
  }, [onCancel]);

  return (
    <div
      className="workspace-opener-dialog-overlay startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="workspace-opener-editor-title"
      onMouseDown={onCancel}
    >
      <div
        className="workspace-opener-dialog startup-progress-dialog flex max-h-[84vh] w-full max-w-[360px] flex-col overflow-hidden border"
        onMouseDown={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key === "Enter" && !(event.target instanceof HTMLTextAreaElement)) {
            event.preventDefault();
          }
        }}
      >
        <div className="workspace-opener-dialog-header px-4 pb-2 pt-4">
          <div className="min-w-0 flex-1">
            <div id="workspace-opener-editor-title" className="text-sm font-medium text-zinc-100">
              {editor.index == null ? "Add workspace opener" : "Edit workspace opener"}
            </div>
            <div className="mt-0.5 text-[11px] text-zinc-500">
              Changes are applied to Desktop settings when you save this opener.
            </div>
          </div>
        </div>

        <div className="workspace-opener-dialog-body min-h-0 flex-1 space-y-4 overflow-y-auto px-4 pb-4 pt-2">
          <div className="workspace-opener-dialog-grid grid grid-cols-2 gap-2">
            <SettingsInput
              label="Display name"
              value={item.label}
              onChange={(label) => onChange({ ...item, label })}
            />
            <SettingsInput
              label="ID"
              value={item.id}
              onChange={(id) => onChange({ ...item, id })}
            />
          </div>

          <label className="block">
            <div className="text-[11px] uppercase tracking-wide text-zinc-500">Type</div>
            <select
              className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
              value={item.kind}
              onChange={(event) =>
                onChange({ ...item, kind: event.target.value as WorkspaceOpenerKind })
              }
            >
              <option value="fileManager">File manager</option>
              <option value="command">Command</option>
            </select>
          </label>

          {item.kind === "command" ? (
            <WorkspaceCommandInput
              value={item.command}
              onChange={(command) => onChange({ ...item, command })}
            />
          ) : null}

          <div className="workspace-opener-icon-field">
            <div className="text-[11px] uppercase tracking-wide text-zinc-500">Icon</div>
            <WorkspaceOpenerIconPicker
              value={item.icon}
              onChange={(icon) => {
                setIconError("");
                onChange({ ...item, icon });
              }}
            />
            <div className="workspace-opener-icon-actions">
              {item.kind === "command" ? (
                <button
                  type="button"
                  disabled={!item.command.trim() || iconBusy != null}
                  onClick={() => void acquireIcon("command", item.command)}
                >
                  {iconBusy === "command" ? (
                    <LoaderCircle size={13} className="animate-spin" aria-hidden="true" />
                  ) : (
                    <RefreshCw size={13} aria-hidden="true" />
                  )}
                  <span>Get from command</span>
                </button>
              ) : null}
              <button
                type="button"
                disabled={iconBusy != null}
                onClick={() => void chooseIconFile()}
              >
                {iconBusy === "file" ? (
                  <LoaderCircle size={13} className="animate-spin" aria-hidden="true" />
                ) : (
                  <Image size={13} aria-hidden="true" />
                )}
                <span>Import icon</span>
              </button>
            </div>
            {iconError ? (
              <div className="workspace-opener-icon-error" role="status">
                {iconError}
              </div>
            ) : null}
          </div>

          {item.kind === "command" ? (
            <label className="block">
              <div className="text-[11px] uppercase tracking-wide text-zinc-500">Arguments</div>
              <div className="workspace-opener-field-help">
                One per line. Use {"{workspace}"} for the workspace path.
              </div>
              <textarea
                className="mt-1 min-h-24 w-full resize-y rounded border border-zinc-800 bg-zinc-950 px-2 py-1.5 font-mono text-xs text-zinc-300 outline-none focus:border-sky-500"
                value={item.args.join("\n")}
                onChange={(event) =>
                  onChange({ ...item, args: event.target.value.split(/\r?\n/) })
                }
              />
            </label>
          ) : null}

          {error ? (
            <div className="rounded bg-rose-500/10 px-3 py-2 text-xs text-rose-200">{error}</div>
          ) : null}
        </div>

        <div className="workspace-opener-dialog-footer flex items-center gap-2 border-t border-zinc-800 px-4 py-3">
          {editor.index != null ? (
            <button
              type="button"
              className={
                deleteConfirm
                  ? "rounded bg-rose-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-rose-400"
                  : "rounded px-2 py-1.5 text-xs text-rose-300 hover:bg-rose-500/10 disabled:opacity-40"
              }
              disabled={!canDelete}
              onClick={onDelete}
            >
              {deleteConfirm ? "Confirm delete" : "Delete"}
            </button>
          ) : null}
          <div className="min-w-0 flex-1" />
          <button
            type="button"
            className="workspace-opener-cancel-button"
            onClick={onCancel}
          >
            Cancel
          </button>
          <button
            type="button"
            className="workspace-opener-save-button"
            onClick={onSave}
          >
            {editor.index == null ? "Add opener" : "Apply changes"}
          </button>
        </div>
      </div>
    </div>
  );
}

function ConfigSettingsEditor({
  overview,
  saveConfigSettings,
  saveConfigYaml,
  saving,
}: {
  overview: SettingsOverview;
  saveConfigSettings: (request: SaveConfigSettingsRequest) => void;
  saveConfigYaml: (content: string) => void;
  saving: boolean;
}) {
  const [agentModelId, setAgentModelId] = useState(overview.configSettings.agentModelId);
  const [agentRules, setAgentRules] = useState(overview.configSettings.agentRules);
  const [toolsManifests, setToolsManifests] = useState(overview.configSettings.toolsManifests);
  const [commandTimeoutMaxMs, setCommandTimeoutMaxMs] = useState(
    overview.configSettings.commandTimeoutMaxMs,
  );
  const [content, setContent] = useState(overview.configYaml);

  useEffect(() => {
    setAgentModelId(overview.configSettings.agentModelId);
    setAgentRules(overview.configSettings.agentRules);
    setToolsManifests(overview.configSettings.toolsManifests);
    setCommandTimeoutMaxMs(overview.configSettings.commandTimeoutMaxMs);
    setContent(overview.configYaml);
  }, [overview]);

  return (
    <div className="space-y-3">
      <SettingsField label="config.yaml" value={overview.configYamlPath} />
      <form
        className="space-y-3"
        onSubmit={(event) => {
          event.preventDefault();
          saveConfigSettings({
            agentModelId,
            agentRules,
            toolsManifests,
            commandTimeoutMaxMs,
          });
        }}
      >
        <ConfigSubsection title="agent">
          <label className="block">
            <div className="text-[11px] uppercase tracking-wide text-zinc-500">Model</div>
            <select
              className="mt-1 h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
              value={agentModelId}
              onChange={(event) => setAgentModelId(event.target.value)}
            >
              <option value="">None (use database default)</option>
              {overview.models.map((model) => (
                <option key={model.id} value={model.id}>
                  {model.isDefault
                    ? `${model.name || model.apiModel} · ${model.apiModel} · default`
                    : `${model.name || model.apiModel} · ${model.apiModel}`}
                </option>
              ))}
            </select>
          </label>
          <StringListEditor
            addLabel="Add rule"
            label="Extra rules"
            value={agentRules}
            onChange={setAgentRules}
          />
        </ConfigSubsection>

        <ConfigSubsection title="tools">
          <StringListEditor
            addLabel="Add manifest"
            label="Manifests"
            value={toolsManifests}
            onChange={setToolsManifests}
          />
          <SettingsInput
            label="Command timeout max ms"
            value={commandTimeoutMaxMs}
            onChange={setCommandTimeoutMaxMs}
          />
        </ConfigSubsection>

        <div className="flex justify-end">
          <button
            type="submit"
            className="rounded border border-sky-500/40 bg-sky-500/10 px-3 py-1.5 text-xs font-medium text-sky-100 hover:bg-sky-500/20 disabled:opacity-60"
            disabled={saving}
          >
            {saving ? "Saving..." : "Save config"}
          </button>
        </div>
      </form>

      <details className="rounded border border-zinc-800">
        <summary className="cursor-pointer list-none px-3 py-2 text-sm font-medium text-zinc-100 hover:bg-zinc-900/60">
          Raw YAML
        </summary>
        <form
          className="space-y-2 border-t border-zinc-800 p-2"
          onSubmit={(event) => {
            event.preventDefault();
            saveConfigYaml(content);
          }}
        >
          <textarea
            className="min-h-80 w-full resize-y rounded border border-zinc-800 bg-zinc-950 p-2 font-mono text-xs leading-5 text-zinc-300 outline-none focus:border-sky-500"
            value={content}
            spellCheck={false}
            onChange={(event) => setContent(event.target.value)}
          />
          <div className="flex justify-end">
            <button
              type="submit"
              className="rounded border border-sky-500/40 bg-sky-500/10 px-3 py-1.5 text-xs font-medium text-sky-100 hover:bg-sky-500/20 disabled:opacity-60"
              disabled={saving}
            >
              {saving ? "Saving..." : "Save raw YAML"}
            </button>
          </div>
        </form>
      </details>
      <div className="text-[11px] leading-5 text-zinc-500">
        Saved to Data home/config.yaml. Structured fields update the same YAML file.
      </div>
    </div>
  );
}

function RuleEditor({
  rules,
  saveRule,
  deleteRule,
  saving,
}: {
  rules: RuleSettings[];
  saveRule: (request: { id: number; rule: string }) => void;
  deleteRule: (id: number) => void;
  saving: boolean;
}) {
  const [draft, setDraft] = useState("");

  function commit(rule: { id: number; rule: string }) {
    const trimmed = rule.rule.trim();
    if (!trimmed) {
      return;
    }
    saveRule({ id: rule.id, rule: trimmed });
  }

  return (
    <div className="space-y-2">
      <form
        className="flex gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          const trimmed = draft.trim();
          if (!trimmed) {
            return;
          }
          saveRule({ id: 0, rule: trimmed });
          setDraft("");
        }}
      >
        <input
          className="h-8 flex-1 rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          placeholder="New rule (e.g. Reply in concise Chinese)"
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
        />
        <button
          className="grid size-8 place-items-center rounded border border-zinc-700 bg-zinc-800 text-zinc-200 hover:bg-zinc-700 disabled:opacity-50"
          disabled={saving || draft.trim().length === 0}
          type="submit"
          title="Add agent rule"
          aria-label="Add agent rule"
        >
          <Plus size={14} aria-hidden="true" />
        </button>
      </form>

      {rules.length === 0 ? (
        <div className="rounded border border-dashed border-zinc-800 px-3 py-3 text-center text-xs text-zinc-500">
          No custom rules yet
        </div>
      ) : (
        <div className="space-y-1">
          {rules.map((rule) => (
            <RuleRow
              key={rule.id}
              rule={rule}
              saving={saving}
              onSave={commit}
              onDelete={deleteRule}
            />
          ))}
        </div>
      )}
      <div className="text-[11px] leading-5 text-zinc-500">
        Custom rules are appended to the agent&apos;s built-in rule list at runtime.
      </div>
    </div>
  );
}

function RuleRow({
  rule,
  saving,
  onSave,
  onDelete,
}: {
  rule: RuleSettings;
  saving: boolean;
  onSave: (rule: { id: number; rule: string }) => void;
  onDelete: (id: number) => void;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(rule.rule);

  useEffect(() => {
    setDraft(rule.rule);
  }, [rule.rule]);

  if (editing) {
    return (
      <form
        className="flex gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          const trimmed = draft.trim();
          if (!trimmed) {
            return;
          }
          onSave({ id: rule.id, rule: trimmed });
          setEditing(false);
        }}
      >
        <input
          autoFocus
          className="h-8 flex-1 rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
        />
        <button
          className="grid size-8 place-items-center rounded border border-sky-500/40 bg-sky-500/10 text-sky-100 hover:bg-sky-500/20 disabled:opacity-50"
          disabled={saving || draft.trim().length === 0}
          type="submit"
          title={saving ? "Saving agent rule" : "Save agent rule"}
          aria-label={saving ? "Saving agent rule" : "Save agent rule"}
        >
          {saving ? (
            <LoaderCircle size={14} className="animate-spin" aria-hidden="true" />
          ) : (
            <Save size={14} aria-hidden="true" />
          )}
        </button>
        <button
          className="grid size-8 place-items-center rounded border border-zinc-800 bg-transparent text-zinc-400 hover:bg-zinc-800"
          onClick={() => {
            setDraft(rule.rule);
            setEditing(false);
          }}
          type="button"
          title="Cancel editing agent rule"
          aria-label="Cancel editing agent rule"
        >
          <X size={14} aria-hidden="true" />
        </button>
      </form>
    );
  }

  return (
    <div className="grid grid-cols-[minmax(0,1fr)_auto] gap-2">
      <div
        className="flex h-8 cursor-text items-center rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300"
        onClick={() => setEditing(true)}
      >
        <span className="truncate" title={rule.rule}>
          {rule.rule}
        </span>
      </div>
      <button
        className="grid size-8 place-items-center rounded border border-zinc-800 bg-transparent text-zinc-400 hover:bg-zinc-800 disabled:opacity-50"
        disabled={saving}
        onClick={() => onDelete(rule.id)}
        type="button"
        title="Delete agent rule"
        aria-label="Delete agent rule"
      >
        <Trash2 size={14} aria-hidden="true" />
      </button>
    </div>
  );
}

function ConfigSubsection({
  children,
  title,
}: {
  children: ReactNode;
  title: string;
}) {
  return (
    <div className="rounded border border-zinc-800 p-2">
      <div className="mb-2 text-xs font-medium text-zinc-100">{title}</div>
      <div className="space-y-2">{children}</div>
    </div>
  );
}

function StringListEditor({
  addLabel,
  label,
  onChange,
  options,
  value,
}: {
  addLabel: string;
  label: string;
  onChange: (value: string[]) => void;
  options?: string[];
  value: string[];
}) {
  function updateItem(index: number, next: string) {
    onChange(value.map((item, itemIndex) => (itemIndex === index ? next : item)));
  }

  function removeItem(index: number) {
    onChange(value.filter((_, itemIndex) => itemIndex !== index));
  }

  return (
    <div>
      <div className="mb-1 text-[11px] uppercase tracking-wide text-zinc-500">{label}</div>
      <div className="space-y-1">
        {value.length === 0 ? (
          <div className="rounded border border-dashed border-zinc-800 px-3 py-3 text-center text-xs text-zinc-500">
            No items
          </div>
        ) : (
          value.map((item, index) => (
            <div key={index} className="grid grid-cols-[minmax(0,1fr)_auto] gap-2">
              {options && options.length > 0 ? (
                <select
                  className="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
                  value={item}
                  onChange={(event) => updateItem(index, event.target.value)}
                >
                  <option value="">Select...</option>
                  {options.map((option) => (
                    <option key={option} value={option}>
                      {option}
                    </option>
                  ))}
                </select>
              ) : (
                <input
                  className="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
                  value={item}
                  onChange={(event) => updateItem(index, event.target.value)}
                />
              )}
              <button
                type="button"
                className="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
                title="Remove item"
                aria-label="Remove item"
                onClick={() => removeItem(index)}
              >
                <X size={14} aria-hidden="true" />
              </button>
            </div>
          ))
        )}
        <button
          type="button"
          className="flex h-8 items-center gap-1 rounded border border-zinc-700 px-2 text-xs text-zinc-300 hover:bg-zinc-800"
          onClick={() => onChange([...value, ""])}
        >
          <Plus size={13} aria-hidden="true" />
          {addLabel}
        </button>
      </div>
    </div>
  );
}

function SettingsInput({
  hideLabel = false,
  label,
  onChange,
  placeholder,
  type = "text",
  value,
}: {
  hideLabel?: boolean;
  label: string;
  onChange: (value: string) => void;
  placeholder?: string;
  type?: string;
  value: string;
}) {
  return (
    <label className="block">
      <div className={hideLabel ? "sr-only" : "text-[11px] uppercase tracking-wide text-zinc-500"}>
        {label}
      </div>
      <input
        className={`${hideLabel ? "" : "mt-1 "}h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500`}
        placeholder={placeholder}
        type={type}
        value={value}
        onChange={(event) => onChange(event.target.value)}
      />
    </label>
  );
}

function SettingsTextarea({
  label,
  onChange,
  placeholder,
  value,
}: {
  label: string;
  onChange: (value: string) => void;
  placeholder?: string;
  value: string;
}) {
  return (
    <label className="block">
      <div className="text-[11px] uppercase tracking-wide text-zinc-500">{label}</div>
      <textarea
        className="mt-1 min-h-20 w-full resize-y rounded border border-zinc-800 bg-zinc-950 px-2 py-1.5 font-mono text-xs leading-5 text-zinc-300 outline-none focus:border-sky-500"
        placeholder={placeholder}
        value={value}
        onChange={(event) => onChange(event.target.value)}
      />
    </label>
  );
}

function IconButton({
  children,
  disabled = false,
  label,
  onClick,
}: {
  children: ReactNode;
  disabled?: boolean;
  label: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      className="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-50"
      disabled={disabled}
      title={label}
      aria-label={label}
      onClick={(event) => {
        event.stopPropagation();
        onClick();
      }}
    >
      {children}
    </button>
  );
}

function SettingsDirectoryInput({
  hideLabel = false,
  label,
  onChange,
  resolvedPath,
  value,
}: {
  hideLabel?: boolean;
  label: string;
  onChange: (value: string) => void;
  resolvedPath: string;
  value: string;
}) {
  async function browseDirectory() {
    const selected = await open({
      defaultPath: resolvedPath || undefined,
      directory: true,
      multiple: false,
    });
    if (typeof selected !== "string") {
      return;
    }
    const normalized = await invoke<string>("normalize_config_path", {
      request: { path: selected },
    });
    onChange(normalized);
  }

  return (
    <label className="block">
      <div className={hideLabel ? "sr-only" : "text-[11px] uppercase tracking-wide text-zinc-500"}>
        {label}
      </div>
      <div className={`${hideLabel ? "" : "mt-1 "}grid grid-cols-[minmax(0,1fr)_auto] gap-2`}>
        <input
          className="h-8 w-full rounded border border-zinc-800 bg-zinc-950 px-2 text-xs text-zinc-300 outline-none focus:border-sky-500"
          title={resolvedPath || value}
          value={value}
          onChange={(event) => onChange(event.target.value)}
        />
        <button
          type="button"
          className="grid size-8 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
          title={`Browse ${label}`}
          aria-label={`Browse ${label}`}
          onClick={() => void browseDirectory()}
        >
          <FolderOpen size={14} aria-hidden="true" />
        </button>
      </div>
    </label>
  );
}

function SettingsSection({
  children,
  subtitle,
  title,
}: {
  children: ReactNode;
  subtitle?: string;
  title: string;
}) {
  return (
    <section className="settings-group">
      <h2 className="sr-only">{title}</h2>
      {subtitle ? (
        <header className="settings-group-header">
          <p className="settings-section-subtitle" title={subtitle}>{subtitle}</p>
        </header>
      ) : null}
      <div className="settings-panel">{children}</div>
    </section>
  );
}

function SettingsPreferenceRow({
  children,
  description,
  title,
}: {
  children: ReactNode;
  description: string;
  title: string;
}) {
  return (
    <div className="settings-preference-row">
      <div className="settings-preference-copy">
        <div className="settings-preference-title">{title}</div>
        <div className="settings-preference-description">{description}</div>
      </div>
      <div className="settings-preference-control">{children}</div>
    </div>
  );
}

function SettingsField({ label, value }: { label: string; value: string }) {
  return (
    <div className="settings-field">
      <div className="text-[11px] uppercase tracking-wide text-zinc-500">{label}</div>
      <div className="mt-1 break-words text-xs leading-5 text-zinc-300" title={value}>
        {value || "Not set"}
      </div>
    </div>
  );
}

function SettingsMuted({ text }: { text: string }) {
  return (
    <div className="rounded border border-dashed border-zinc-800 px-3 py-4 text-center text-xs text-zinc-500">
      {text}
    </div>
  );
}

function ChildSessionListView({
  offset,
  onOffsetChange,
  openChild,
  parent,
  refreshKey,
}: {
  offset: number;
  onOffsetChange: (offset: number) => void;
  openChild: (child: ChildSessionSummary) => void;
  parent: SessionSummary;
  refreshKey: number;
}) {
  const [items, setItems] = useState<ChildSessionSummary[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const page = Math.floor(offset / CHILD_SESSION_PAGE_SIZE) + 1;

  useEffect(() => {
    let cancelled = false;
    async function loadChildren() {
      setLoading(true);
      setError(null);
      try {
        const result = await invoke<ChildSessionPage>("list_child_sessions", {
          request: {
            parentId: parent.id,
            offset,
            limit: CHILD_SESSION_PAGE_SIZE,
          },
        });
        if (!cancelled) {
          setItems(result.items);
          setHasMore(result.hasMore);
        }
      } catch (caught) {
        if (!cancelled) {
          setError(errorMessage(caught));
        }
      } finally {
        if (!cancelled) {
          setLoading(false);
        }
      }
    }
    void loadChildren();
    return () => {
      cancelled = true;
    };
  }, [offset, parent.id, refreshKey]);

  return (
    <section className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="min-h-0 flex-1 overflow-auto px-2 py-2">
        {loading && items.length === 0 ? (
          <EmptyState text="Loading child sessions..." />
        ) : error ? (
          <EmptyState text={error} />
        ) : items.length > 0 ? (
          <div className="space-y-2">
            {items.map((child) => (
              <button
                key={child.id}
                type="button"
                className="w-full rounded-lg border border-zinc-800 bg-zinc-900/70 p-3 text-left hover:border-zinc-700 hover:bg-zinc-900"
                onClick={() => openChild(child)}
              >
                <div className="flex items-start gap-2">
                  <span className="grid size-8 shrink-0 place-items-center rounded-lg bg-zinc-800 text-zinc-400">
                    <GitBranch size={15} aria-hidden="true" />
                  </span>
                  <div className="min-w-0 flex-1">
                    <div className="flex min-w-0 items-center gap-2">
                      <span className="truncate text-sm font-medium text-zinc-100">
                        {child.title}
                      </span>
                      <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] uppercase text-zinc-400">
                        {child.agentKind}
                      </span>
                    </div>
                    <div className="mt-1 line-clamp-2 text-xs leading-5 text-zinc-500">
                      {child.preview || child.currentModelId || "No conversation preview"}
                    </div>
                    <div className="mt-1 text-[10px] text-zinc-600">
                      {formatDateTime(child.updatedAt)}
                      {child.currentModelId ? ` · ${child.currentModelId}` : ""}
                    </div>
                  </div>
                  <SessionStatusIcon
                    agentLiveStatus={normalizeAgentLiveStatus(child.agentLiveStatus)}
                    status={normalizeStatus(child.status)}
                  />
                </div>
              </button>
            ))}
          </div>
        ) : (
          <EmptyState text="No child sessions" />
        )}
      </div>
      <div className="flex shrink-0 items-center justify-center gap-3 border-t border-zinc-800 px-3 py-2">
        <button
          type="button"
          className="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
          disabled={loading || offset <= 0}
          title="Previous page"
          aria-label="Previous page"
          onClick={() => onOffsetChange(Math.max(0, offset - CHILD_SESSION_PAGE_SIZE))}
        >
          <ChevronLeft size={14} aria-hidden="true" />
        </button>
        <span className="min-w-14 text-center text-[11px] text-zinc-500">Page {page}</span>
        <button
          type="button"
          className="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
          disabled={loading || !hasMore}
          title="Next page"
          aria-label="Next page"
          onClick={() => onOffsetChange(offset + CHILD_SESSION_PAGE_SIZE)}
        >
          <ChevronRight size={14} aria-hidden="true" />
        </button>
      </div>
    </section>
  );
}

function ReadOnlyChildTimelineView({
  child,
  refreshKey,
  theme,
}: {
  child: ChildSessionSummary;
  refreshKey: number;
  theme: AppTheme;
}) {
  const [timeline, setTimeline] = useState<ChatItem[]>([]);
  const [page, setPage] = useState(1);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const lastRefreshKeyRef = useRef(refreshKey);

  async function loadTimeline(nextPage: number) {
    setLoading(true);
    setError(null);
    try {
      const result = await invoke<ChatPage>("load_subagent_timeline", {
        request: {
          childId: child.id,
          sessionDbPath: "",
          page: nextPage,
          pageSize: SUBAGENT_CONVERSATION_PAGE_SIZE,
        },
      });
      setTimeline(await hydrateToolIcons(result.items));
      setPage(result.page);
      setHasMore(result.hasMore);
    } catch (caught) {
      setError(errorMessage(caught));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    setTimeline([]);
    setPage(1);
    setHasMore(false);
    void loadTimeline(1);
  }, [child.id]);

  useEffect(() => {
    if (refreshKey === lastRefreshKeyRef.current) {
      return;
    }
    lastRefreshKeyRef.current = refreshKey;
    void loadTimeline(page);
  }, [refreshKey]);

  return (
    <section className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex shrink-0 items-center justify-center gap-3 border-b border-zinc-800 px-3 py-2">
        <button
          type="button"
          className="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
          disabled={loading || page <= 1}
          title="Previous timeline page"
          aria-label="Previous timeline page"
          onClick={() => void loadTimeline(page - 1)}
        >
          <ChevronLeft size={14} aria-hidden="true" />
        </button>
        <span className="min-w-20 text-center text-[11px] text-zinc-500">
          Page {page} · Read only
        </span>
        <button
          type="button"
          className="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-40"
          disabled={loading || !hasMore}
          title="Next timeline page"
          aria-label="Next timeline page"
          onClick={() => void loadTimeline(page + 1)}
        >
          <ChevronRight size={14} aria-hidden="true" />
        </button>
      </div>
      <div className="relative min-h-0 flex-1">
        {loading && timeline.length === 0 ? (
          <EmptyState text="Loading child timeline..." />
        ) : error ? (
          <EmptyState text={error} />
        ) : timeline.length > 0 ? (
          <Virtuoso
            key={`${child.id}:${page}`}
            data={timeline}
            className="timeline-virtuoso"
            style={{ height: "100%" }}
            initialTopMostItemIndex={{ index: "LAST", align: "end" }}
            increaseViewportBy={400}
            computeItemKey={(_index, item) => timelineItemKey(item)}
            itemContent={(_index, item) => (
              <div style={{ paddingLeft: 8, paddingRight: 8, paddingBottom: 8 }}>
                <ChatItemCard
                  item={item}
                  theme={theme}
                  onAssistantContextMenu={(event) => event.preventDefault()}
                />
              </div>
            )}
          />
        ) : (
          <EmptyState text="No child conversation records" />
        )}
        {loading && timeline.length > 0 ? (
          <div className="timeline-page-loader timeline-page-loader-overlay">Refreshing...</div>
        ) : null}
      </div>
    </section>
  );
}

function SessionListView({
  addSessionContext,
  chooseProjectWorkspace,
  loadMoreProjectSessions,
  loading,
  loadingProjects,
  onSessionContextMenu,
  projectCollapseOverrides,
  projectSessions,
  projects,
  query,
  recentSessions,
  setQuery,
  toggleProject,
  openSession,
  openSessionInNewWindow,
  dragSessionInNewWindow,
}: {
  addSessionContext: (project: ProjectSummary, session: SessionSummary) => void;
  chooseProjectWorkspace: (project: ProjectSummary) => void;
  loadMoreProjectSessions: (projectId: string) => void;
  loading: boolean;
  loadingProjects: boolean;
  onSessionContextMenu: (event: ReactMouseEvent, session: SessionSummary) => void;
  projectCollapseOverrides: ProjectCollapseOverrides;
  projectSessions: Record<string, ProjectSessionState>;
  projects: ProjectSummary[];
  query: string;
  recentSessions: SessionSummary[];
  setQuery: (value: string) => void;
  toggleProject: (project: ProjectSummary) => void;
  openSession: (session: SessionSummary) => void;
  openSessionInNewWindow: (session: SessionSummary) => void;
  dragSessionInNewWindow: (session: SessionSummary) => Promise<boolean>;
}) {
  const [listMode, setListMode] = useState<"projects" | "sessions">("projects");

  return (
    <section className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="home-list-controls shrink-0 px-3 pb-2 pt-2">
        <label className="sr-only" htmlFor="session-search">
          Search sessions
        </label>
        <input
          id="session-search"
          className="h-9 w-full rounded border border-zinc-800 bg-zinc-900 px-3 text-sm outline-none placeholder:text-zinc-500 focus:border-sky-500"
          placeholder="Search sessions"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
        />
        <div className="home-list-switcher" role="tablist" aria-label="Home list view">
          <button
            type="button"
            role="tab"
            className={`home-list-switcher-button ${listMode === "projects" ? "is-active" : ""}`}
            aria-selected={listMode === "projects"}
            aria-controls="home-project-list"
            onClick={() => setListMode("projects")}
          >
            Projects
          </button>
          <button
            type="button"
            role="tab"
            className={`home-list-switcher-button ${listMode === "sessions" ? "is-active" : ""}`}
            aria-selected={listMode === "sessions"}
            aria-controls="home-session-list"
            onClick={() => setListMode("sessions")}
          >
            Sessions
          </button>
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-auto px-2 pb-4 pt-1">
        {listMode === "projects" ? (
          <section
            id="home-project-list"
            role="tabpanel"
            aria-label="Projects"
          >
          {loadingProjects && projects.length === 0 ? (
            <HomeListStatus text="Loading projects..." loading />
          ) : projects.length > 0 ? (
            <div className="space-y-1">
              {projects.map((project) => {
                const collapsed = projectIsCollapsed(project, projectCollapseOverrides);
                const page = projectSessions[project.id];
                return (
                  <div key={project.id} className="rounded-md">
                    <div className="group flex min-h-9 items-center gap-1 rounded-md px-1 hover:bg-zinc-900/60">
                      <button
                        type="button"
                        className="flex min-w-0 flex-1 items-center gap-2 rounded px-1 py-1.5 text-left text-xs text-zinc-300"
                        aria-expanded={!collapsed}
                        onClick={() => toggleProject(project)}
                      >
                        <ProjectFolderIcon expanded={!collapsed} />
                        <span className="truncate font-medium">{project.name}</span>
                      </button>
                      <button
                        type="button"
                        className="grid size-7 shrink-0 place-items-center rounded text-zinc-500 opacity-70 hover:bg-zinc-800 hover:text-zinc-200 group-hover:opacity-100 focus:opacity-100"
                        title="Choose session directory"
                        aria-label={`Choose a session directory for ${project.name}`}
                        onClick={() => chooseProjectWorkspace(project)}
                      >
                        <Plus size={14} aria-hidden="true" />
                      </button>
                    </div>
                    {!collapsed ? (
                      <div className="project-session-list">
                        {page?.items.length ? (
                          <div className="space-y-0.5">
                            {page.items.map((session) => (
                              <SessionCard
                                key={session.id}
                                nested
                                addToContext={() => addSessionContext(project, session)}
                                onContextMenu={onSessionContextMenu}
                                session={session}
                                openSession={openSession}
                                openSessionInNewWindow={openSessionInNewWindow}
                                dragSessionInNewWindow={dragSessionInNewWindow}
                              />
                            ))}
                          </div>
                        ) : page?.loading ? (
                          <HomeListStatus text="Loading sessions..." loading />
                        ) : page?.error ? (
                          <HomeListStatus text={page.error} />
                        ) : (
                          <HomeListStatus text={query.trim() ? "No matching sessions" : "No sessions"} />
                        )}
                        {page?.hasMore ? (
                          <ProjectLoadMoreSentinel
                            loading={page.loading}
                            onVisible={() => loadMoreProjectSessions(project.id)}
                          />
                        ) : null}
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          ) : (
            <HomeListStatus text="No projects" />
          )}
          </section>
        ) : (
          <section
            id="home-session-list"
            role="tabpanel"
            aria-label="Sessions"
          >
          {loading && recentSessions.length === 0 ? (
            <HomeListStatus text="Loading sessions..." loading />
          ) : recentSessions.length > 0 ? (
            <div className="space-y-0.5">
              {recentSessions.map((session) => (
                <SessionCard
                  key={session.id}
                  onContextMenu={onSessionContextMenu}
                  session={session}
                  openSession={openSession}
                  openSessionInNewWindow={openSessionInNewWindow}
                  dragSessionInNewWindow={dragSessionInNewWindow}
                />
              ))}
            </div>
          ) : (
            <HomeListStatus text={query.trim() ? "No matching sessions" : "No sessions yet"} />
          )}
          </section>
        )}
      </div>
    </section>
  );
}

function HomeListStatus({ loading = false, text }: { loading?: boolean; text: string }) {
  return (
    <div className="flex min-h-9 items-center gap-2 px-3 text-[11px] text-zinc-600">
      {loading ? <LoaderCircle size={12} className="animate-spin" aria-hidden="true" /> : null}
      <span className="truncate">{text}</span>
    </div>
  );
}

function ProjectLoadMoreSentinel({
  loading,
  onVisible,
}: {
  loading: boolean;
  onVisible: () => void;
}) {
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  const onVisibleRef = useRef(onVisible);
  onVisibleRef.current = onVisible;

  useEffect(() => {
    const node = sentinelRef.current;
    if (!node || loading) {
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          onVisibleRef.current();
        }
      },
      { rootMargin: "160px 0px" },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [loading]);

  return (
    <div ref={sentinelRef} className="flex h-8 items-center justify-center text-zinc-600">
      {loading ? <LoaderCircle size={12} className="animate-spin" aria-label="Loading more sessions" /> : null}
    </div>
  );
}

function SessionCard({
  addToContext,
  nested = false,
  onContextMenu,
  session,
  openSession,
  openSessionInNewWindow,
  dragSessionInNewWindow,
}: {
  addToContext?: () => void;
  nested?: boolean;
  onContextMenu: (event: ReactMouseEvent, session: SessionSummary) => void;
  session: SessionSummary;
  openSession: (session: SessionSummary) => void;
  openSessionInNewWindow: (session: SessionSummary) => void;
  dragSessionInNewWindow: (session: SessionSummary) => Promise<boolean>;
}) {
  const status = normalizeStatus(session.status);
  const agentLiveStatus = normalizeAgentLiveStatus(session.agentLiveStatus);
  const pointerDragRef = useRef<{
    pointerId: number;
    originX: number;
    originY: number;
    active: boolean;
  } | null>(null);
  const nativeDragRef = useRef<Promise<boolean> | null>(null);
  const suppressClickRef = useRef(false);
  const [dragging, setDragging] = useState(false);

  function clearPointerDrag() {
    pointerDragRef.current = null;
    setDragging(false);
  }

  function handlePointerDown(event: ReactPointerEvent<HTMLButtonElement>) {
    if (event.button !== 0 || event.pointerType !== "mouse") {
      return;
    }
    pointerDragRef.current = {
      pointerId: event.pointerId,
      originX: event.screenX,
      originY: event.screenY,
      active: false,
    };
    suppressClickRef.current = false;
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function handlePointerMove(event: ReactPointerEvent<HTMLButtonElement>) {
    const drag = pointerDragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) {
      return;
    }
    if (
      !drag.active &&
      !hasPassedSessionDetachThreshold(
        { x: drag.originX, y: drag.originY },
        { x: event.screenX, y: event.screenY },
      )
    ) {
      return;
    }
    drag.active = true;
    suppressClickRef.current = true;
    event.preventDefault();
    setDragging(true);
    if (!nativeDragRef.current) {
      const nativeDrag = dragSessionInNewWindow(session);
      nativeDragRef.current = nativeDrag;
      void nativeDrag.then(() => {
        if (nativeDragRef.current !== nativeDrag) {
          return;
        }
        nativeDragRef.current = null;
        clearPointerDrag();
        window.setTimeout(() => {
          suppressClickRef.current = false;
        }, 0);
      });
    }
  }

  function handlePointerUp(event: ReactPointerEvent<HTMLButtonElement>) {
    const drag = pointerDragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) {
      return;
    }
    const nativeDrag = nativeDragRef.current;
    const shouldDetach = drag.active && isScreenPointOutsideBounds(
      { x: event.screenX, y: event.screenY },
      {
        left: window.screenX,
        top: window.screenY,
        width: window.outerWidth,
        height: window.outerHeight,
      },
    );
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    clearPointerDrag();
    if (!drag.active) {
      return;
    }
    event.preventDefault();
    window.setTimeout(() => {
      suppressClickRef.current = false;
    }, 0);
    if (!nativeDrag && shouldDetach) {
      openSessionInNewWindow(session);
    }
  }

  function handlePointerCancel(event: ReactPointerEvent<HTMLButtonElement>) {
    if (pointerDragRef.current?.pointerId !== event.pointerId) {
      return;
    }
    const wasActive = pointerDragRef.current.active;
    clearPointerDrag();
    if (wasActive && !nativeDragRef.current) {
      window.setTimeout(() => {
        suppressClickRef.current = false;
      }, 0);
    }
  }

  return (
    <div
      className={
        dragging
          ? "group flex w-full items-center rounded bg-sky-500/10 opacity-70"
          : "group flex w-full items-center rounded hover:bg-zinc-900"
      }
    >
      <button
        type="button"
        aria-grabbed={dragging}
        className={`min-w-0 flex-1 ${dragging ? "cursor-grabbing" : "cursor-grab"} ${nested ? "pl-3" : "pl-2"} py-1.5 text-left`}
        onClick={(event) => {
          if (suppressClickRef.current) {
            event.preventDefault();
            suppressClickRef.current = false;
            return;
          }
          openSession(session);
        }}
        onContextMenu={(event) => onContextMenu(event, session)}
        onLostPointerCapture={handlePointerCancel}
        onPointerCancel={handlePointerCancel}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
      >
        <div className="flex min-h-6 items-center gap-2">
          {!nested ? (
            <MessageSquare size={13} className="shrink-0 text-zinc-600" aria-hidden="true" />
          ) : null}
          <div className="min-w-0 flex-1 truncate text-xs text-zinc-300" title={sessionHint(session)}>
            {session.title}
          </div>
          <SessionStatusIcon agentLiveStatus={agentLiveStatus} status={status} />
        </div>
      </button>
      {addToContext ? (
        <button
          type="button"
          className="mr-1 grid size-7 shrink-0 place-items-center rounded text-zinc-500 opacity-0 transition-opacity hover:bg-zinc-800 hover:text-zinc-200 group-hover:opacity-100 focus:opacity-100"
          title="Add session to context"
          aria-label={`Add ${session.title || "session"} to context`}
          onClick={addToContext}
        >
          <MessageSquarePlus size={14} aria-hidden="true" />
        </button>
      ) : null}
    </div>
  );
}

function SessionStatusIcon({
  agentLiveStatus,
  status,
}: {
  agentLiveStatus: AgentLiveStatus;
  status: SessionStatus;
}) {
  const label = `${statusLabels[status]} · ${agentLiveLabels[agentLiveStatus]}`;
  const iconClass = statusIconClasses[status];
  const liveClass = agentLiveIconClasses[agentLiveStatus];
  const iconProps = {
    size: 16,
    strokeWidth: 2.2,
    "aria-hidden": true,
  };

  let icon: ReactNode;
  switch (status) {
    case "ready":
      icon = <Circle {...iconProps} />;
      break;
    case "running":
      icon = <LoaderCircle {...iconProps} className="animate-spin" />;
      break;
    case "completed":
      icon = <CheckCircle2 {...iconProps} />;
      break;
    case "error":
      icon = <CircleAlert {...iconProps} />;
      break;
    case "stopped":
    case "interrupted":
      icon = <CirclePause {...iconProps} />;
      break;
    case "shutdown":
    case "runtime_stopped":
      icon = <OctagonMinus {...iconProps} />;
      break;
    default:
      icon = <CircleHelp {...iconProps} />;
      break;
  }

  return (
    <span
      className={`grid size-7 shrink-0 place-items-center rounded-full ${iconClass} ${liveClass}`}
      title={label}
      aria-label={label}
    >
      {icon}
    </span>
  );
}

function sessionHint(session: SessionSummary): string {
  const time = formatDateTime(session.updatedAt);
  if (!time) {
    return session.workspace || "No workspace";
  }
  if (!session.workspace.trim()) {
    return time;
  }
  return `${time} · ${session.workspace}`;
}

function SessionContextMenu({
  menu,
  openInNewWindow,
  openers,
  openWorkspaceWith,
  requestDelete,
  requestRename,
  requestManagement,
  requestStop,
  stoppingSessionId,
}: {
  menu: { x: number; y: number; session: SessionSummary };
  openInNewWindow: (session: SessionSummary) => void;
  openers: WorkspaceOpenersSettings;
  openWorkspaceWith: (session: SessionSummary, openerId: string) => void;
  requestDelete: (session: SessionSummary) => void;
  requestRename: (session: SessionSummary) => void;
  requestManagement: (session: SessionSummary) => void;
  requestStop: (session: SessionSummary) => void;
  stoppingSessionId: string | null;
}) {
  const enabledOpeners = openers.items.filter((item) => item.enabled);
  const defaultOpener =
    enabledOpeners.find((opener) => opener.id === openers.defaultId) ??
    enabledOpeners[0] ??
    null;
  const alternateOpeners = enabledOpeners.filter(
    (opener) => opener.id !== defaultOpener?.id,
  );
  const [openWithMenuOpen, setOpenWithMenuOpen] = useState(false);
  const menuWidth = 208;
  const menuLeft = Math.max(
    8,
    Math.min(menu.x, window.innerWidth - menuWidth - 8),
  );
  const canStopAgent = menu.session.agentLiveStatus === "alive";
  const mainItemCount =
    1 +
    (defaultOpener ? 1 : 0) +
    (alternateOpeners.length > 0 ? 1 : 0) +
    3 +
    (canStopAgent ? 1 : 0);
  const mainMenuHeight = mainItemCount * 36 + 18;
  const submenuTopOffset = 36 + (defaultOpener ? 36 : 0);
  const submenuHeight = alternateOpeners.length * 36 + 8;
  const requiredHeight = Math.max(mainMenuHeight, submenuTopOffset + submenuHeight);
  const menuTop = Math.max(
    8,
    Math.min(menu.y, window.innerHeight - Math.min(window.innerHeight - 16, requiredHeight) - 8),
  );
  const submenuSpaceLeft = menuLeft - 8;
  const submenuSpaceRight = window.innerWidth - (menuLeft + menuWidth) - 8;
  const submenuOverlaysMain =
    Math.max(submenuSpaceLeft, submenuSpaceRight) < menuWidth + 4;
  const submenuOpensLeft =
    !submenuOverlaysMain && submenuSpaceLeft > submenuSpaceRight;
  const hasWorkspace = menu.session.workspace.trim().length > 0;

  useEffect(() => {
    setOpenWithMenuOpen(false);
  }, [menu.session.id, menu.x, menu.y]);

  return (
    <div
      className="floating-menu-surface fixed z-50 w-52 overflow-visible rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
      style={{ left: menuLeft, top: menuTop }}
      role="menu"
      aria-label="Session actions"
      onMouseDown={(event) => event.stopPropagation()}
      onContextMenu={(event) => event.preventDefault()}
    >
      <button
        type="button"
        className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
        role="menuitem"
        onClick={() => openInNewWindow(menu.session)}
      >
        <PanelRightOpen size={14} aria-hidden="true" />
        <span>Open in new window</span>
      </button>
      {defaultOpener ? (
        <button
          type="button"
          className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:text-zinc-600"
          role="menuitem"
          disabled={!hasWorkspace}
          onClick={() => openWorkspaceWith(menu.session, defaultOpener.id)}
        >
          <WorkspaceOpenerIcon icon={defaultOpener.icon} size={14} />
          <span className="min-w-0 flex-1 truncate">Open with {defaultOpener.label}</span>
          <Check size={13} className="text-sky-300" aria-hidden="true" />
        </button>
      ) : null}
      {alternateOpeners.length > 0 ? (
        <div
          className="relative"
          onMouseEnter={() => setOpenWithMenuOpen(true)}
          onMouseLeave={() => setOpenWithMenuOpen(false)}
        >
          <button
            type="button"
            className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:text-zinc-600"
            role="menuitem"
            aria-haspopup="menu"
            aria-expanded={openWithMenuOpen}
            disabled={!hasWorkspace}
            onFocus={() => setOpenWithMenuOpen(true)}
            onClick={() => setOpenWithMenuOpen(true)}
          >
            <FolderOpen size={14} aria-hidden="true" />
            <span className="min-w-0 flex-1 truncate">Open with</span>
            <ChevronRight size={13} aria-hidden="true" />
          </button>
          {openWithMenuOpen ? (
            <div
              className={`floating-menu-surface absolute top-0 z-[51] max-h-[calc(100vh-16px)] w-52 overflow-y-auto rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl ${submenuOverlaysMain ? "left-0" : submenuOpensLeft ? "right-full mr-1" : "left-full ml-1"}`}
              style={submenuOverlaysMain ? { top: -submenuTopOffset } : undefined}
              role="menu"
              aria-label="Open session workspace with"
            >
              {alternateOpeners.map((opener) => (
                <button
                  key={opener.id}
                  type="button"
                  className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
                  role="menuitem"
                  onClick={() => openWorkspaceWith(menu.session, opener.id)}
                >
                  <WorkspaceOpenerIcon icon={opener.icon} size={14} />
                  <span className="min-w-0 flex-1 truncate">{opener.label}</span>
                </button>
              ))}
            </div>
          ) : null}
        </div>
      ) : null}
      <button
        type="button"
        className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
        role="menuitem"
        onClick={() => requestManagement(menu.session)}
      >
        <SlidersHorizontal size={14} aria-hidden="true" />
        <span>Session management</span>
      </button>
      {canStopAgent ? (
        <button
          type="button"
          className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:cursor-wait disabled:text-zinc-600"
          role="menuitem"
          disabled={stoppingSessionId === menu.session.id}
          onClick={() => requestStop(menu.session)}
        >
          <CircleStop size={14} aria-hidden="true" />
          <span>
            {stoppingSessionId === menu.session.id ? "Stopping agent..." : "Stop agent"}
          </span>
        </button>
      ) : null}
      <button
        type="button"
        className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900"
        role="menuitem"
        onClick={() => requestRename(menu.session)}
      >
        <Edit3 size={14} aria-hidden="true" />
        <span>Rename</span>
      </button>
      <div className="my-1 border-t border-zinc-800" />
      <button
        type="button"
        className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-rose-200 hover:bg-rose-500/10"
        role="menuitem"
        onClick={() => requestDelete(menu.session)}
      >
        <Trash2 size={14} aria-hidden="true" />
        <span>Delete session</span>
      </button>
    </div>
  );
}

function MessageContextMenu({
  menu,
  copyContent,
}: {
  menu: { x: number; y: number; content: string };
  copyContent: () => void;
}) {
  const left = Math.min(menu.x, window.innerWidth - 180);
  const top = Math.min(menu.y, window.innerHeight - 56);

  return (
    <div
      className="floating-menu-surface fixed z-50 w-44 overflow-hidden rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
      style={{ left: Math.max(8, left), top: Math.max(8, top) }}
      onMouseDown={(event) => event.stopPropagation()}
      onContextMenu={(event) => event.preventDefault()}
    >
      <button
        type="button"
        className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:text-zinc-600"
        disabled={!menu.content.trim()}
        onClick={copyContent}
      >
        <Copy size={14} aria-hidden="true" />
        <span>Copy content</span>
      </button>
    </div>
  );
}

function DeleteSessionDialog({
  deleteWorkspace,
  session,
  setDeleteWorkspace,
  onCancel,
  onConfirm,
}: {
  deleteWorkspace: boolean;
  session: SessionSummary;
  setDeleteWorkspace: (value: boolean) => void;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const hasWorkspace = session.workspace.trim().length > 0;

  return (
    <div
      className="modal-overlay fixed inset-0 z-50 grid place-items-center px-4"
      role="dialog"
      aria-modal="true"
      aria-label="Delete session"
    >
      <div className="modal-surface w-full max-w-sm rounded border border-zinc-700 bg-zinc-950 p-3 shadow-2xl">
        <div className="text-sm font-medium text-zinc-100">Delete this session?</div>
        <div className="mt-2 text-xs leading-5 text-zinc-400">
          This removes the session record and session directory. Workspace deletion is optional.
        </div>
        <div className="mt-3 rounded border border-zinc-800 bg-zinc-900/50 p-2">
          <div className="truncate text-xs font-medium text-zinc-100">{session.title}</div>
          <div className="mt-1 truncate text-[11px] text-zinc-500" title={session.workspace}>
            {session.workspace || "No workspace"}
          </div>
        </div>
        <div className="mt-3">
          <SettingsCheckbox
            checked={deleteWorkspace}
            disabled={!hasWorkspace}
            label="Delete workspace directory"
            onChange={setDeleteWorkspace}
          />
        </div>
        {deleteWorkspace ? (
          <div className="mt-2 rounded border border-rose-500/30 bg-rose-500/10 px-2 py-1.5 text-[11px] leading-4 text-rose-100">
            This will delete the workspace directory from disk. Please confirm the path above.
          </div>
        ) : null}
        <div className="modal-actions mt-4 flex flex-wrap justify-end gap-2">
          <button
            type="button"
            className="rounded border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-900"
            onClick={onCancel}
          >
            Cancel
          </button>
          <button
            type="button"
            className="rounded border border-rose-500/40 bg-rose-500/15 px-3 py-1.5 text-xs text-rose-100 hover:bg-rose-500/25"
            onClick={onConfirm}
          >
            Delete
          </button>
        </div>
      </div>
    </div>
  );
}

function TruncateConversationDialog({
  item,
  busy,
  onCancel,
  onConfirm,
}: {
  item: ChatItem;
  busy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  // Show up to ~6 lines of the prompt so the user can confirm they're
  // resetting the right one — long pastes get truncated with an
  // ellipsis to keep the modal compact.
  const preview = (item.content || "").trim();
  const previewLines = preview
    .split(/\r?\n/)
    .slice(0, 6)
    .map((line) => line.length > 200 ? `${line.slice(0, 200)}…` : line)
    .join("\n");
  const previewTruncated = preview.length > previewLines.length;

  return (
    <div
      className="modal-overlay fixed inset-0 z-50 grid place-items-center px-4"
      role="dialog"
      aria-modal="true"
      aria-label="Reset conversation"
    >
      <div className="modal-surface w-full max-w-sm rounded border border-zinc-700 bg-zinc-950 p-3 shadow-2xl">
        <div className="text-sm font-medium text-zinc-100">Reset conversation from this message?</div>
        <div className="mt-2 text-xs leading-5 text-zinc-400">
          The selected prompt and every reply that came after it will be deleted from
          this session's history. The prompt itself will be copied back into the
          composer so you can edit and resend.
        </div>
        <pre className="mt-3 max-h-40 overflow-auto whitespace-pre-wrap break-words rounded border border-zinc-800 bg-zinc-900/50 px-2 py-1.5 text-xs leading-5 text-zinc-200">
{previewLines || "(empty prompt)"}
{previewTruncated ? "\n…" : null}
        </pre>
        <div className="modal-actions mt-4 flex flex-wrap justify-end gap-2">
          <button
            type="button"
            className="rounded border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-900"
            onClick={onCancel}
            disabled={busy}
          >
            Cancel
          </button>
          <button
            type="button"
            className="rounded border border-rose-500/40 bg-rose-500/15 px-3 py-1.5 text-xs text-rose-100 hover:bg-rose-500/25 disabled:opacity-60"
            onClick={onConfirm}
            disabled={busy}
          >
            {busy ? "Resetting…" : "Reset"}
          </button>
        </div>
      </div>
    </div>
  );
}

function RenameSessionDialog({
  session,
  title,
  setTitle,
  onCancel,
  onConfirm,
}: {
  session: SessionSummary;
  title: string;
  setTitle: (value: string) => void;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  return (
    <div
      className="modal-overlay fixed inset-0 z-50 grid place-items-center px-4"
      role="dialog"
      aria-modal="true"
      aria-label="Rename session"
    >
      <form
        className="modal-surface w-full max-w-sm rounded border border-zinc-700 bg-zinc-950 p-3 shadow-2xl"
        onSubmit={(event) => {
          event.preventDefault();
          onConfirm();
        }}
      >
        <div className="text-sm font-medium text-zinc-100">Rename session</div>
        <div className="mt-2 text-xs leading-5 text-zinc-400">
          Give this session a stable title for the session list.
        </div>
        <input
          autoFocus
          className="mt-3 h-9 w-full rounded border border-zinc-800 bg-zinc-900 px-3 text-sm text-zinc-100 outline-none focus:border-sky-500"
          value={title}
          onChange={(event) => setTitle(event.target.value)}
        />
        <div className="mt-2 truncate text-[11px] text-zinc-500" title={session.workspace}>
          {session.workspace || "No workspace"}
        </div>
        <div className="modal-actions mt-4 flex flex-wrap justify-end gap-2">
          <button
            type="button"
            className="rounded border border-zinc-700 px-3 py-1.5 text-xs text-zinc-300 hover:bg-zinc-900"
            onClick={onCancel}
          >
            Cancel
          </button>
          <button
            type="submit"
            className="rounded border border-sky-500/40 bg-sky-500/15 px-3 py-1.5 text-xs text-sky-100 hover:bg-sky-500/25"
          >
            Rename
          </button>
        </div>
      </form>
    </div>
  );
}

function ChatView({
  autoFollowRequestKey,
  contextRecovery,
  firstItemIndex,
  runFailure,
  runIsRunning,
  hasOlder,
  loading,
  loadingOlder,
  loadOlder,
  olderError,
  session,
  streamPreview,
  theme,
  timeline,
  onRequestTruncate,
  onContinueFromTail,
}: {
  autoFollowRequestKey: number;
  contextRecovery: ContextRecoverySnapshot | null;
  firstItemIndex: number;
  runFailure: AgentRunError | null;
  runIsRunning: boolean;
  hasOlder: boolean;
  loading: boolean;
  loadingOlder: boolean;
  loadOlder: () => Promise<ChatItem[]>;
  olderError: string | null;
  session: SessionSummary;
  streamPreview: StreamPreview | null;
  theme: AppTheme;
  timeline: ChatItem[];
  onRequestTruncate: (item: ChatItem) => void;
  onContinueFromTail: () => void;
}) {
  const virtuosoRef = useRef<VirtuosoHandle | null>(null);
  const loadingOlderRef = useRef(false);
  const loadOlderRef = useRef(loadOlder);
  const autoFollowRef = useRef(true);
  const pointerDownInTimelineRef = useRef(false);
  const [autoFollow, setAutoFollow] = useState(true);
  const [atTop, setAtTop] = useState(false);
  const [messageMenu, setMessageMenu] = useState<{
    x: number;
    y: number;
    content: string;
  } | null>(null);
  // Render every cache delta immediately; the model's own chunk cadence is
  // the only pacing mechanism, so the UI never falls behind a fast stream.
  const activeStreamPreview =
    streamPreview && streamPreview.sessionId === session.id &&
    (streamPreview.text.trim() || streamPreview.reasoning.trim())
      ? streamPreview
      : null;

  useEffect(() => {
    loadOlderRef.current = loadOlder;
  }, [loadOlder]);

  useEffect(() => {
    loadingOlderRef.current = false;
    setAtTop(false);
  }, [session.id]);

  // Stream cache content is a temporary projection of the assistant
  // conversation that has not landed in the DB yet. Keeping that projection
  // inside Virtuoso gives streaming and persisted messages identical layout,
  // scrolling, Markdown rendering and context-menu behavior.
  const displayedTimeline = useMemo<ChatItem[]>(() => {
    const items = [...timeline];
    let tailSeq = items[items.length - 1]?.itemSeq ?? 0;
    if (activeStreamPreview) {
      tailSeq += 1;
      items.push({
        id: Number.MIN_SAFE_INTEGER,
        sessionId: session.id,
        itemSeq: tailSeq,
        ts: "",
        kind: "assistant",
        role: "assistant",
        content: activeStreamPreview.text,
        reasoning: activeStreamPreview.reasoning,
        status: "running",
        metadata: { streaming: true },
      });
    }
    if (contextRecovery) {
      tailSeq += 1;
      items.push({
        id: Number.MIN_SAFE_INTEGER + 1,
        sessionId: session.id,
        itemSeq: tailSeq,
        ts: "",
        kind: "context_recovery",
        role: "assistant",
        content: "",
        status: "running",
        metadata: {
          contextRecovery: true,
          startedAt: contextRecovery.startedAt,
          events: contextRecovery.events,
        },
      });
    }
    if (runFailure) {
      tailSeq += 1;
      items.push({
        id: Number.MIN_SAFE_INTEGER + 2,
        sessionId: session.id,
        itemSeq: tailSeq,
        ts: "",
        kind: "run_failure",
        role: null,
        content: agentRunErrorMessage(runFailure),
        status: "error",
      });
    }
    return items;
  }, [activeStreamPreview, contextRecovery, runFailure, session.id, timeline]);

  function setAutoFollowMode(enabled: boolean) {
    autoFollowRef.current = enabled;
    setAutoFollow(enabled);
  }

  function scrollToLatest(behavior: "auto" | "smooth" = "auto") {
    virtuosoRef.current?.scrollToIndex({
      index: "LAST",
      align: "end",
      behavior,
    });
  }

  function activateAutoFollow() {
    setAutoFollowMode(true);
    scrollToLatest("smooth");
  }

  function cancelAutoFollowFromUserInput() {
    if (autoFollowRef.current) {
      setAutoFollowMode(false);
    }
  }

  useEffect(() => {
    setAutoFollowMode(true);
    const frame = window.requestAnimationFrame(() => scrollToLatest());
    return () => window.cancelAnimationFrame(frame);
  }, [autoFollowRequestKey, session.id]);

  useEffect(() => {
    if (!autoFollow) {
      return;
    }
    const frame = window.requestAnimationFrame(() => scrollToLatest());
    return () => window.cancelAnimationFrame(frame);
  }, [autoFollow, displayedTimeline]);

  useEffect(() => {
    function releasePointer() {
      pointerDownInTimelineRef.current = false;
    }
    window.addEventListener("pointerup", releasePointer);
    window.addEventListener("pointercancel", releasePointer);
    return () => {
      window.removeEventListener("pointerup", releasePointer);
      window.removeEventListener("pointercancel", releasePointer);
    };
  }, []);

  useEffect(() => {
    if (!messageMenu) {
      return;
    }
    function closeMenu() {
      setMessageMenu(null);
    }
    window.addEventListener("mousedown", closeMenu);
    window.addEventListener("keydown", closeMenu);
    return () => {
      window.removeEventListener("mousedown", closeMenu);
      window.removeEventListener("keydown", closeMenu);
    };
  }, [messageMenu]);

  function handleStartReached() {
    if (loadingOlderRef.current || loadingOlder || loading) {
      return;
    }
    if (timeline.length === 0 || !hasOlder) {
      return;
    }
    loadingOlderRef.current = true;
    void loadOlderRef.current().finally(() => {
      loadingOlderRef.current = false;
    });
  }

  useEffect(() => {
    if (
      atTop &&
      hasOlder &&
      !loading &&
      !loadingOlder &&
      !olderError &&
      !loadingOlderRef.current
    ) {
      handleStartReached();
    }
  }, [atTop, firstItemIndex, hasOlder, loading, loadingOlder, olderError]);

  return (
    <section className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
      {loading && !contextRecovery ? (
        <EmptyState text="Loading conversation..." />
      ) : displayedTimeline.length > 0 ? (
        <Virtuoso
          key={session.id}
          ref={virtuosoRef}
          data={displayedTimeline}
          firstItemIndex={firstItemIndex}
          className="timeline-virtuoso"
          style={{ height: "100%" }}
          initialTopMostItemIndex={{ index: "LAST", align: "end" }}
          followOutput={() => autoFollowRef.current ? "auto" : false}
          atBottomThreshold={80}
          atTopStateChange={setAtTop}
          increaseViewportBy={400}
          startReached={handleStartReached}
          components={{
            Header: () => (
              <div className="timeline-history-header" aria-live="polite">
                {loadingOlder ? (
                  <span>Loading previous messages...</span>
                ) : olderError ? (
                  <button type="button" onClick={handleStartReached}>
                    Retry loading previous messages
                  </button>
                ) : !hasOlder ? (
                  <span>Beginning of conversation</span>
                ) : null}
              </div>
            ),
          }}
          totalListHeightChanged={() => {
            if (autoFollowRef.current) {
              window.requestAnimationFrame(() => {
                if (autoFollowRef.current) {
                  scrollToLatest();
                }
              });
            }
          }}
          onWheel={cancelAutoFollowFromUserInput}
          onTouchMove={cancelAutoFollowFromUserInput}
          onPointerDown={() => {
            pointerDownInTimelineRef.current = true;
          }}
          onScroll={() => {
            if (pointerDownInTimelineRef.current) {
              cancelAutoFollowFromUserInput();
            }
          }}
          computeItemKey={(_index, item) => timelineItemKey(item)}
          itemContent={(_index, item) => (
            <div style={{ paddingLeft: 8, paddingRight: 8, paddingBottom: 8 }}>
              <ChatItemCard
                item={item}
                theme={theme}
                onAssistantContextMenu={(event, content) => {
                  event.preventDefault();
                  event.stopPropagation();
                  setMessageMenu({ x: event.clientX, y: event.clientY, content });
                }}
                onRequestTruncate={(target) => onRequestTruncate(target)}
              />
            </div>
          )}
        />
      ) : (
        <EmptyState text="No conversation records" />
      )}
      {displayedTimeline.length > 0 ? (
        <button
          type="button"
          className={`timeline-follow-button ${autoFollow ? "timeline-follow-button-active" : ""}`}
          title={autoFollow ? "Auto-follow enabled" : "Enable auto-follow"}
          aria-label={autoFollow ? "Auto-follow enabled" : "Enable auto-follow"}
          aria-pressed={autoFollow}
          onClick={activateAutoFollow}
        >
          <ArrowDown size={15} strokeWidth={2.2} />
        </button>
      ) : null}
      {shouldShowContinue({
        timeline,
        hasRunFailure: runFailure != null,
        runIsRunning,
      }) ? (
        <button
          type="button"
          className="timeline-continue-button"
          title="Continue conversation"
          aria-label="Continue conversation"
          onClick={onContinueFromTail}
        >
          <span>Continue</span>
        </button>
      ) : null}
      {messageMenu ? (
        <MessageContextMenu
          menu={messageMenu}
          copyContent={() => {
            const content = messageMenu.content;
            setMessageMenu(null);
            void copyTextToClipboard(content);
          }}
        />
      ) : null}
    </section>
  );
}

function ChatItemCard({
  item,
  theme,
  onAssistantContextMenu,
  onRequestTruncate,
}: {
  item: ChatItem;
  theme: AppTheme;
  onAssistantContextMenu: (event: ReactMouseEvent, content: string) => void;
  onRequestTruncate?: (item: ChatItem) => void;
}) {
  const label = item.role || item.kind;
  const isTool = item.kind === "tool";
  const isStreaming = item.metadata?.streaming === true;

  if (item.kind === "run_failure") {
    return <RunFailureCard message={item.content} />;
  }

  if (item.metadata?.contextRecovery === true) {
    return <ContextRecoveryMessage item={item} />;
  }

  if (isTool) {
    return <ToolItemCard item={item} theme={theme} />;
  }

  return (
    <article
      className={
        item.role === "user"
          ? "timeline-message-user-row"
          : item.role === "assistant"
            ? "timeline-message timeline-message-assistant"
            : "timeline-message timeline-message-neutral"
      }
    >
      {item.role === "user" ? (
        isRecoveryItem(item) ? (
          <RecoveryUserCard item={item} />
        ) : (
          <div className="timeline-user-bubble-row">
            <div className="timeline-user-bubble-group">
              <div className="timeline-user-bubble">
                <UserMessageContent item={item} />
              </div>
              <div className="timeline-user-bubble-actions" aria-label="Message actions">
                <CopyMessageButton content={item.content} />
                {onRequestTruncate ? (
                  <button
                    type="button"
                    className="timeline-user-bubble-action timeline-user-bubble-action-reset"
                    title="Reset conversation from this message"
                    aria-label="Reset conversation from this message"
                    onClick={(event) => {
                      event.preventDefault();
                      event.stopPropagation();
                      onRequestTruncate(item);
                    }}
                  >
                    <RefreshCw size={12} aria-hidden="true" />
                  </button>
                ) : null}
              </div>
            </div>
          </div>
        )
      ) : item.role !== "assistant" ? (
        <div className="timeline-meta mb-1 flex items-center gap-2 text-[11px]">
          <span className="uppercase tracking-wide">{label}</span>
          {item.status ? <span>{item.status}</span> : null}
        </div>
      ) : null}
      {item.role === "assistant" && item.reasoning && item.reasoning.trim().length > 0 ? (
        <AssistantThinkingDetails
          reasoning={item.reasoning}
          open={isStreaming ? !item.content.trim() : undefined}
        />
      ) : null}
      {item.role === "assistant" &&
      item.content &&
      item.content.trim().length > 0 ? (
        <div onContextMenu={(event) => onAssistantContextMenu(event, item.content)}>
          <MarkdownContent value={item.content} />
        </div>
      ) : item.role !== "assistant" && item.role !== "user" ? (
        <pre className="timeline-pre max-h-64 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
          {item.content || (item.reasoning && item.reasoning.trim().length > 0
            ? "[thinking only]"
            : "")}
        </pre>
      ) : null}
    </article>
  );
}

function RunFailureCard({ message }: { message: string }) {
  return (
    <article className="timeline-message timeline-run-failure-message" role="alert">
      <div className="timeline-run-failure-card">
        <div className="timeline-run-failure-header">
          <CircleAlert size={15} strokeWidth={2.1} aria-hidden="true" />
          <span>Response failed</span>
        </div>
        <p className="timeline-run-failure-detail">{message}</p>
      </div>
    </article>
  );
}

function ContextRecoveryMessage({ item }: { item: ChatItem }) {
  const startedAt =
    typeof item.metadata?.startedAt === "number"
      ? item.metadata.startedAt
      : Date.now();
  const events = contextRecoveryEventsFromMetadata(item.metadata);
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, []);

  return (
    <article className="timeline-message context-recovery-message" aria-live="polite">
      <div className="context-recovery-card">
        <div className="context-recovery-header">
          <LoaderCircle size={15} className="animate-spin" aria-hidden="true" />
          <span className="context-recovery-title">Recovering conversation context</span>
          <span className="context-recovery-elapsed">
            {formatContextRecoveryElapsed(now - startedAt)}
          </span>
        </div>
        <ol className="context-recovery-timeline" aria-label="Context recovery progress">
          {events.map((event, index) => {
            const running = index === events.length - 1;
            return (
              <li
                key={event.sequence}
                className={`context-recovery-step ${running ? "context-recovery-step-running" : ""}`}
              >
                <span className="context-recovery-step-icon" aria-hidden="true">
                  {running ? (
                    <LoaderCircle size={13} className="animate-spin" />
                  ) : (
                    <Check size={13} />
                  )}
                </span>
                <span>{event.message}</span>
              </li>
            );
          })}
        </ol>
      </div>
    </article>
  );
}

function contextRecoveryEventsFromMetadata(
  metadata: Record<string, unknown> | null | undefined,
): Array<{ sequence: number; message: string; timestamp: number }> {
  if (!Array.isArray(metadata?.events)) {
    return [];
  }
  return metadata.events.flatMap((candidate, index) => {
    if (!candidate || typeof candidate !== "object") {
      return [];
    }
    const event = candidate as Record<string, unknown>;
    if (typeof event.message !== "string" || !event.message.trim()) {
      return [];
    }
    return [{
      sequence: typeof event.sequence === "number" ? event.sequence : index,
      message: event.message,
      timestamp: typeof event.timestamp === "number" ? event.timestamp : 0,
    }];
  });
}

function formatContextRecoveryElapsed(milliseconds: number): string {
  const totalSeconds = Math.max(0, Math.floor(milliseconds / 1_000));
  if (totalSeconds < 60) {
    return `${totalSeconds}s`;
  }
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}m ${seconds.toString().padStart(2, "0")}s`;
}

function CopyMessageButton({ content }: { content: string }) {
  const [status, setStatus] = useState<"idle" | "copied" | "failed">("idle");
  const resetTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (resetTimerRef.current != null) {
        window.clearTimeout(resetTimerRef.current);
      }
    };
  }, []);

  async function copyMessage(event: ReactMouseEvent<HTMLButtonElement>) {
    event.preventDefault();
    event.stopPropagation();
    const copied = await copyTextToClipboard(content);
    setStatus(copied ? "copied" : "failed");
    if (resetTimerRef.current != null) {
      window.clearTimeout(resetTimerRef.current);
    }
    resetTimerRef.current = window.setTimeout(() => {
      setStatus("idle");
      resetTimerRef.current = null;
    }, 1_800);
  }

  const feedback = status === "copied" ? "Copied" : status === "failed" ? "Copy failed" : "Copy";

  return (
    <button
      type="button"
      className={
        status === "copied"
          ? "timeline-user-bubble-action timeline-user-bubble-action-copy-success"
          : status === "failed"
            ? "timeline-user-bubble-action timeline-user-bubble-action-copy-failed"
            : "timeline-user-bubble-action"
      }
      title={feedback}
      aria-label={feedback}
      disabled={!content.trim()}
      onClick={(event) => void copyMessage(event)}
    >
      {status === "copied" ? (
        <Check size={12} aria-hidden="true" />
      ) : status === "failed" ? (
        <CircleAlert size={12} aria-hidden="true" />
      ) : (
        <Copy size={12} aria-hidden="true" />
      )}
      <span className="sr-only" aria-live="polite">
        {feedback}
      </span>
    </button>
  );
}

function isRecoveryItem(item: ChatItem): boolean {
  return item.metadata?.recovery === true;
}

function RecoveryUserCard({ item }: { item: ChatItem }) {
  // Collapsed by default — the disclosure is opt-in, same rule as
  // `AssistantThinkingDetails`. The recovery banner only matters if
  // the user actively wants to inspect it.
  return (
    <details className="timeline-recovery-card">
      <summary className="timeline-recovery-summary">
        <RefreshCw size={13} strokeWidth={2.1} aria-hidden="true" />
        <span>Context recovered &mdash; continuing task</span>
      </summary>
      <div className="timeline-recovery-body">
        <UserMessageContent item={item} />
      </div>
    </details>
  );
}

function UserMessageContent({ item }: { item: ChatItem }) {
  const parts = userContentPartsFromMetadata(item.metadata);
  if (!parts) {
    return (
      <pre className="timeline-user-pre whitespace-pre-wrap break-words text-xs leading-5">
        {item.content || "(无内容)"}
      </pre>
    );
  }

  return (
    <div className="user-content-parts">
      {parts.map((part, index) => (
        <UserContentPartView
          // Stored user content has no stable per-part id, so item + index is the record order key.
          key={`${item.id}-${index}`}
          part={part}
        />
      ))}
    </div>
  );
}

function UserContentPartView({ part }: { part: UserContentRenderPart }) {
  if (part.kind === "text") {
    if (part.imageMeta) {
      return <ImageAttachmentMetaView meta={part.imageMeta} />;
    }

    return (
      <pre className="timeline-user-pre whitespace-pre-wrap break-words text-xs leading-5">
        {part.text || "(无内容)"}
      </pre>
    );
  }

  if (part.kind === "image") {
    return <ImageContentPart part={part} />;
  }

  if (part.kind === "audio") {
    return (
      <div className="user-media-block">
        {part.src ? <audio className="user-media-control" controls src={part.src} /> : null}
        <AttachmentPlaceholder icon={<File size={15} />} label={part.label} />
      </div>
    );
  }

  if (part.kind === "video") {
    return (
      <div className="user-media-block">
        {part.src ? <video className="user-video-preview" controls src={part.src} /> : null}
        <MediaCaption label={part.label} mediaType={part.mediaType} />
      </div>
    );
  }

  if (part.kind === "document") {
    if (part.text) {
      return (
        <pre className="timeline-user-pre whitespace-pre-wrap break-words text-xs leading-5">
          {part.text}
        </pre>
      );
    }

    return (
      <button
        type="button"
        className="user-attachment-card"
        title={part.src ?? part.label}
        onClick={() => {
          if (part.src) {
            void openMarkdownLink(part.src);
          }
        }}
      >
        <File size={15} aria-hidden="true" />
        <span className="min-w-0 flex-1 truncate text-left">{part.label}</span>
        {part.mediaType ? <span className="user-attachment-type">{part.mediaType}</span> : null}
      </button>
    );
  }

  return (
    <div className="user-unknown-part">
      <div className="user-unknown-label">{part.label}</div>
      <pre className="timeline-user-pre whitespace-pre-wrap break-words text-xs leading-5">
        {part.text}
      </pre>
    </div>
  );
}

function ImageContentPart({
  part,
}: {
  part: Extract<UserContentRenderPart, { kind: "image" }>;
}) {
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const [viewerOpen, setViewerOpen] = useState(false);
  const imageRef = useRef<HTMLImageElement | null>(null);

  useEffect(() => {
    if (!menu) {
      return;
    }
    function closeMenu() {
      setMenu(null);
    }
    window.addEventListener("mousedown", closeMenu);
    window.addEventListener("keydown", closeMenu);
    return () => {
      window.removeEventListener("mousedown", closeMenu);
      window.removeEventListener("keydown", closeMenu);
    };
  }, [menu]);

  return (
    <div className="user-media-block">
      {part.src ? (
        <button
          type="button"
          className="user-image-button"
          title="View image"
          onClick={() => setViewerOpen(true)}
          onContextMenu={(event) => {
            event.preventDefault();
            event.stopPropagation();
            setMenu({ x: event.clientX, y: event.clientY });
          }}
        >
          <img ref={imageRef} className="user-image-preview" src={part.src} alt={part.label} />
        </button>
      ) : (
        <div
          onContextMenu={(event) => {
            event.preventDefault();
            event.stopPropagation();
            setMenu({ x: event.clientX, y: event.clientY });
          }}
        >
          <AttachmentPlaceholder icon={<Image size={15} />} label={part.label} />
        </div>
      )}
      <MediaCaption label={part.label} mediaType={part.mediaType} />
      {menu ? (
        <ImageItemContextMenu
          menu={menu}
          canCopyImage={Boolean(part.src)}
          copyImage={() => {
            setMenu(null);
            if (part.src) {
              void copyImageToClipboard(part.src, imageRef.current).catch((caught) => {
                console.warn("failed to copy image", caught);
              });
            }
          }}
        />
      ) : null}
      {viewerOpen && part.src ? (
        <ImageViewerModal
          src={part.src}
          label={part.label}
          onClose={() => setViewerOpen(false)}
        />
      ) : null}
    </div>
  );
}

function ImageItemContextMenu({
  menu,
  canCopyImage,
  copyImage,
}: {
  menu: { x: number; y: number };
  canCopyImage: boolean;
  copyImage: () => void;
}) {
  const left = Math.min(menu.x, window.innerWidth - 180);
  const top = Math.min(menu.y, window.innerHeight - 56);

  return (
    <div
      className="floating-menu-surface fixed z-50 w-44 overflow-hidden rounded border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
      style={{ left: Math.max(8, left), top: Math.max(8, top) }}
      onMouseDown={(event) => event.stopPropagation()}
      onContextMenu={(event) => event.preventDefault()}
    >
      <button
        type="button"
        className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs text-zinc-200 hover:bg-zinc-900 disabled:text-zinc-600"
        disabled={!canCopyImage}
        onClick={copyImage}
      >
        <Copy size={14} aria-hidden="true" />
        <span>Copy image</span>
      </button>
    </div>
  );
}

function ImageViewerModal({
  src,
  label,
  onClose,
}: {
  src: string;
  label: string;
  onClose: () => void;
}) {
  return (
    <Lightbox
      open
      close={onClose}
      slides={[{ src, alt: label }]}
      plugins={[Zoom]}
      carousel={{ finite: true }}
      controller={{ closeOnBackdropClick: true }}
      zoom={{
        maxZoomPixelRatio: 4,
        scrollToZoom: true,
      }}
    />
  );
}

function ImageAttachmentMetaView({ meta }: { meta: ImageAttachmentMeta }) {
  const title = meta.label || meta.description || "Image attachment";
  const subtitle = [meta.mime, meta.sourceKind, meta.origin].filter(Boolean).join(" · ");

  return (
    <div className="user-image-meta" title={meta.source}>
      <Image size={14} aria-hidden="true" />
      <span className="min-w-0 flex-1 truncate">{title}</span>
      {subtitle ? <span className="user-attachment-type">{subtitle}</span> : null}
    </div>
  );
}

function MediaCaption({ label, mediaType }: { label: string; mediaType?: string }) {
  return (
    <div className="user-media-caption" title={label}>
      <span className="truncate">{label}</span>
      {mediaType ? <span>{mediaType}</span> : null}
    </div>
  );
}

function AttachmentPlaceholder({ icon, label }: { icon: ReactNode; label: string }) {
  return (
    <div className="user-attachment-card" title={label}>
      {icon}
      <span className="min-w-0 flex-1 truncate text-left">{label}</span>
    </div>
  );
}

function ThinkingItemCard({
  item,
  open,
}: {
  item: ChatItem;
  open: boolean;
}) {
  const visibleStatus = item.status && item.status !== "complete" ? item.status : null;
  return (
    <details className="thinking-block" open={open}>
      <summary className="thinking-summary">
        <Sparkles size={13} strokeWidth={1.8} aria-hidden="true" />
        <span className="min-w-0 truncate">Thinking</span>
        {visibleStatus ? <span className="timeline-status">{visibleStatus}</span> : null}
        <ChevronRight
          size={13}
          strokeWidth={2}
          className="thinking-chevron thinking-chevron-collapsed"
          aria-hidden="true"
        />
        <ChevronDown
          size={13}
          strokeWidth={2}
          className="thinking-chevron thinking-chevron-expanded"
          aria-hidden="true"
        />
      </summary>
      <div className="thinking-content">
        <MarkdownContent value={item.content || "Empty thinking"} muted />
      </div>
    </details>
  );
}

function AssistantThinkingDetails({
  reasoning,
  open,
}: {
  reasoning: string;
  open?: boolean;
}) {
  return (
    <details className="thinking-block timeline-message-thinking" open={open}>
      <summary className="thinking-summary">
        <Sparkles size={13} strokeWidth={1.8} aria-hidden="true" />
        <span className="min-w-0 truncate">Thinking</span>
        <ChevronRight
          size={13}
          strokeWidth={2}
          className="thinking-chevron thinking-chevron-collapsed"
          aria-hidden="true"
        />
        <ChevronDown
          size={13}
          strokeWidth={2}
          className="thinking-chevron thinking-chevron-expanded"
          aria-hidden="true"
        />
      </summary>
      <div className="thinking-content">
        <MarkdownContent value={reasoning} muted />
      </div>
    </details>
  );
}

function ToolItemCard({ item, theme }: { item: ChatItem; theme: AppTheme }) {
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [toolCall, setToolCall] = useState<ToolCall | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(false);
  const [failedIconSrc, setFailedIconSrc] = useState<string | null>(null);
  const icon = selectToolIcon(
    item.toolIcons ?? [],
    theme === "light" || theme === "light-glass" ? "light" : "dark",
  );
  const iconSrc = icon?.src.trim() || null;
  const statusIndicator = item.status ? toolStatusIndicator(item.status) : null;

  async function loadDetails(force = false): Promise<ToolCall | null> {
    if (toolCall && !force) {
      return toolCall;
    }
    if ((loaded || loading) && !force) {
      return toolCall;
    }

    if (item.toolCallDbId == null) {
      setLoaded(true);
      setError("Tool detail id is missing.");
      return null;
    }

    setLoading(true);
    setError(null);
    try {
      const record = await invoke<ToolCall | null>("load_tool_call", {
        sessionId: item.sessionId,
        toolCallDbId: item.toolCallDbId,
        toolCallId: item.toolCallId ?? null,
      });
      setToolCall(record);
      if (!record) {
        setError("Tool detail was not found.");
      }
      return record;
    } catch (caught) {
      setError(errorMessage(caught));
      return null;
    } finally {
      setLoaded(true);
      setLoading(false);
    }
  }

  const tone = item.status === "error" ? "timeline-foldout-error" : "timeline-foldout-success";

  return (
    <>
      <details
        className={`timeline-foldout ${tone}`}
        onToggle={(event) => {
          if (event.currentTarget.open) {
            void loadDetails();
          }
        }}
      >
        <summary className="timeline-foldout-summary">
          {iconSrc && failedIconSrc !== iconSrc ? (
            <img
              className="size-4 shrink-0 object-contain"
              src={iconSrc}
              alt=""
              aria-hidden="true"
              loading="lazy"
              referrerPolicy="no-referrer"
              onError={() => setFailedIconSrc(iconSrc)}
            />
          ) : (
            <span
              className="inline-flex size-4 shrink-0 items-center justify-center"
              aria-hidden="true"
            >
              {toolEmojiFromMetadata(item.metadata, item.toolCallId)}
            </span>
          )}
          <span className="min-w-0 truncate">{toolSummaryLabel(item.content)}</span>
          {statusIndicator ? (
            <span
              className="timeline-status timeline-status-symbol tool-status-indicator"
              role="img"
              title={statusIndicator.label}
              aria-label={statusIndicator.label}
            >
              {statusIndicator.symbol}
            </span>
          ) : null}
          <button
            type="button"
            className="tool-inspector-button"
            title="Tool details"
            aria-label="Tool details"
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
              setInspectorOpen(true);
              void loadDetails();
            }}
          >
            <CircleHelp size={13} strokeWidth={2} aria-hidden="true" />
          </button>
          <ChevronRight
            className="timeline-foldout-chevron"
            size={14}
            strokeWidth={2.1}
            aria-hidden="true"
          />
        </summary>
        <div className="timeline-detail-panel">
          <div className="timeline-meta mb-1 text-[11px] uppercase tracking-wide">
            Arguments
          </div>
          {loading ? (
            <pre className="timeline-pre max-h-64 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
              Loading arguments...
            </pre>
          ) : error ? (
            <pre className="timeline-pre max-h-64 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
              {error}
            </pre>
          ) : toolCall ? (
            <div className="json-tree-scroll max-h-80 overflow-auto">
              <JsonTree value={toolCall.args} />
            </div>
          ) : (
            <pre className="timeline-pre max-h-64 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
              {"{}"}
            </pre>
          )}
        </div>
      </details>
      {inspectorOpen ? (
        <ToolInspectorDialog
          error={error}
          item={item}
          loading={loading}
          onClose={() => setInspectorOpen(false)}
          onRefresh={() => {
            void loadDetails(true);
          }}
          toolCall={toolCall}
          theme={theme}
        />
      ) : null}
    </>
  );
}

function ToolInspectorDialog({
  error,
  item,
  loading,
  onClose,
  onRefresh,
  toolCall,
  theme,
}: {
  error: string | null;
  item: ChatItem;
  loading: boolean;
  onClose: () => void;
  onRefresh: () => void;
  toolCall: ToolCall | null;
  theme: AppTheme;
}) {
  const hasSubagentTab = toolCall?.toolName === "subagent";
  const [activeTab, setActiveTab] = useState<"basic" | "conversation">("basic");
  const [conversationRefreshKey, setConversationRefreshKey] = useState(0);

  useEffect(() => {
    if (!hasSubagentTab && activeTab === "conversation") {
      setActiveTab("basic");
    }
  }, [activeTab, hasSubagentTab]);

  return (
    <div className="tool-inspector-backdrop" onMouseDown={onClose}>
      <div className="tool-inspector-dialog" onMouseDown={(event) => event.stopPropagation()}>
        <div className="tool-inspector-header">
          <div className="min-w-0">
            <div className="truncate text-sm font-medium text-zinc-100">
              Tool details
            </div>
            <div className="mt-0.5 truncate text-[11px] text-zinc-500">
              {toolCall?.toolName ?? toolSummaryLabel(item.content)}
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              className="tool-inspector-icon-button"
              title="Refresh"
              aria-label="Refresh"
              onClick={() => {
                if (activeTab === "conversation") {
                  setConversationRefreshKey((value) => value + 1);
                } else {
                  onRefresh();
                }
              }}
            >
              <RefreshCw size={14} />
            </button>
            <button
              type="button"
              className="tool-inspector-icon-button"
              title="Close"
              aria-label="Close"
              onClick={onClose}
            >
              <X size={15} />
            </button>
          </div>
        </div>
        <div className="tool-inspector-tabs">
          <button
            type="button"
            className={activeTab === "basic" ? "is-active" : ""}
            onClick={() => setActiveTab("basic")}
          >
            Basic
          </button>
          {hasSubagentTab ? (
            <button
              type="button"
              className={activeTab === "conversation" ? "is-active" : ""}
              onClick={() => setActiveTab("conversation")}
            >
              Conversation
            </button>
          ) : null}
        </div>
        <div className="tool-inspector-body">
          {loading ? (
            <EmptyState text="Loading tool details" />
          ) : error ? (
            <EmptyState text={error} />
          ) : toolCall ? (
            activeTab === "conversation" && hasSubagentTab ? (
              <SubagentConversationPanel
                refreshKey={conversationRefreshKey}
                theme={theme}
                toolCall={toolCall}
              />
            ) : (
              <ToolBasicPanel toolCall={toolCall} theme={theme} />
            )
          ) : (
            <EmptyState text="Tool details are not available" />
          )}
        </div>
      </div>
    </div>
  );
}

function ToolBasicPanel({
  toolCall,
  theme,
}: {
  toolCall: ToolCall;
  theme: AppTheme;
}) {
  return (
    <div className="tool-basic-grid">
      <ToolInfoRow label="Tool" value={toolCall.toolName} />
      <ToolInfoRow label="Status" value={toolCall.status} />
      <ToolInfoRow label="Call ID" value={toolCall.toolCallId} />
      <ToolInfoRow label="Run ID" value={toolCall.runId} />
      <ToolInfoRow label="Started" value={formatDateTime(toolCall.startedAt)} />
      <ToolInfoRow label="Finished" value={toolCall.finishedAt ? formatDateTime(toolCall.finishedAt) : ""} />
      <ToolJsonBlock label="Arguments" value={toolCall.args} theme={theme} />
      <ToolResultBlock value={toolCall.resultText ?? ""} theme={theme} />
      <ToolJsonBlock label="Metadata" value={toolCall.metadata} theme={theme} />
    </div>
  );
}

function SubagentConversationPanel({
  refreshKey,
  theme,
  toolCall,
}: {
  refreshKey: number;
  theme: AppTheme;
  toolCall: ToolCall;
}) {
  const info = subagentInfoFromToolCall(toolCall);
  const [timeline, setTimeline] = useState<ChatItem[]>([]);
  const [page, setPage] = useState(1);
  const [total, setTotal] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const totalPages = Math.max(1, Math.ceil(total / SUBAGENT_CONVERSATION_PAGE_SIZE));

  async function loadTimeline(nextPage = 1) {
    if (!info.childId || !info.sessionDbPath) {
      setLoaded(true);
      setError("Subagent session information is missing.");
      return;
    }

    setLoading(true);
    setError(null);
    try {
      const result = await invoke<ChatPage>("load_subagent_timeline", {
        request: {
          childId: info.childId,
          sessionDbPath: info.sessionDbPath,
          page: nextPage,
          pageSize: SUBAGENT_CONVERSATION_PAGE_SIZE,
        },
      });
      setTimeline(await hydrateToolIcons(result.items));
      setPage(result.page);
      setTotal(result.total);
      setLoaded(true);
    } catch (caught) {
      setError(errorMessage(caught));
      setLoaded(true);
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    if (refreshKey <= 0) {
      return;
    }
    void loadTimeline(page);
  }, [refreshKey]);

  useEffect(() => {
    setTimeline([]);
    setPage(1);
    setTotal(0);
    setLoaded(false);
    setError(null);
    void loadTimeline(1);
  }, [info.childId, info.sessionDbPath]);

  return (
    <div className="tool-basic-grid tool-basic-grid--fill">
      <ToolInfoRow label="Child agent" value={info.childId} />
      <ToolInfoRow label="Session DB" value={info.sessionDbPath} />
      <ToolInfoRow label="Conversation" value={info.conversationPath} />
      <div className="subagent-conversation-panel">
        {loading && !loaded ? (
          <EmptyState text="Loading subagent conversation..." />
        ) : error ? (
          <EmptyState text={error} />
        ) : timeline.length > 0 ? (
          <>
            <div className="subagent-pagination">
              <button
                type="button"
                className="subagent-page-button"
                disabled={loading || page <= 1}
                onClick={() => void loadTimeline(page - 1)}
              >
                Previous
              </button>
              <div className="subagent-page-label">
                Page {page} / {totalPages} · {total} items
              </div>
              <button
                type="button"
                className="subagent-page-button"
                disabled={loading || page >= totalPages}
                onClick={() => void loadTimeline(page + 1)}
              >
                Next
              </button>
            </div>
            <div className="subagent-conversation-scroll">
              <Virtuoso
                key={`${info.childId}:${page}`}
                data={timeline}
                className="subagent-conversation-virtuoso"
                style={{ height: "100%" }}
                increaseViewportBy={300}
                computeItemKey={(_index, item) => timelineItemKey(item)}
                itemContent={(_index, item) => (
                  <div style={{ paddingLeft: 8, paddingRight: 8, paddingBottom: 9 }}>
                    <ChatItemCard
                      item={item}
                      theme={theme}
                      onAssistantContextMenu={(event) => event.preventDefault()}
                    />
                  </div>
                )}
              />
            </div>
          </>
        ) : error ? (
          <EmptyState text={error} />
        ) : loaded ? (
          <EmptyState text="No subagent conversation records" />
        ) : (
          <EmptyState text="Subagent conversation has not loaded yet" />
        )}
      </div>
    </div>
  );
}

function subagentInfoFromToolCall(toolCall: ToolCall): SubagentInfo {
  const metadata = toolCall.metadata ?? {};
  const result = parseJsonObject(toolCall.resultText);
  return {
    childId: asString(metadata.child_id) ?? asString(result?.child_id) ?? "",
    sessionDbPath:
      asString(metadata.session_db_path) ?? asString(result?.session_db_path) ?? "",
    conversationPath:
      asString(metadata.conversation_path) ?? asString(result?.conversation_path) ?? "",
  };
}

function ToolInfoRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="tool-info-row">
      <div>{label}</div>
      <div title={value}>{value || "-"}</div>
    </div>
  );
}

const JSON_INLINE_VALUE_MAX = 60;
const JSON_LIST_PREVIEW_MAX = 80;
const JSON_PREVIEW_SCALAR_MAX = 24;
const JSON_DEFAULT_EXPAND_DEPTH = 1;

function JsonTree({ value }: { value: unknown }) {
  const [raw, setRaw] = useState(false);
  return (
    <div className="json-tree">
      <div className="json-tree-toolbar">
        <button
          type="button"
          className="json-tree-button"
          onClick={() => setRaw((previous) => !previous)}
        >
          {raw ? "Tree" : "Raw"}
        </button>
        <button
          type="button"
          className="json-tree-button"
          title="Copy JSON"
          onClick={() => void copyTextToClipboard(prettyJson(value))}
        >
          <Copy size={12} strokeWidth={2} aria-hidden="true" />
          Copy
        </button>
      </div>
      {raw ? (
        <pre className="timeline-pre json-tree-raw max-h-72 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
          {prettyJson(value)}
        </pre>
      ) : (
        <div className="json-tree-body">
          <JsonValueView value={value} depth={0} />
        </div>
      )}
    </div>
  );
}

function JsonValueView({ value, depth }: { value: unknown; depth: number }) {
  if (Array.isArray(value)) {
    return <JsonArray value={value} depth={depth} />;
  }
  if (isRecord(value)) {
    return <JsonObject value={value} depth={depth} />;
  }
  return <JsonScalarBlock value={value} />;
}

function JsonObject({ value, depth }: { value: Record<string, unknown>; depth: number }) {
  const entries = Object.entries(value);
  if (entries.length === 0) {
    return <div className="json-empty">{"{ }"}</div>;
  }
  return (
    <div className="json-branch">
      {entries.map(([key, child]) => (
        <div className="json-pair" key={key}>
          <JsonProperty name={key} value={child} depth={depth} />
        </div>
      ))}
    </div>
  );
}

function JsonArray({ value, depth }: { value: unknown[]; depth: number }) {
  if (value.length === 0) {
    return <div className="json-empty">[ ]</div>;
  }
  return (
    <div className="json-branch">
      {value.map((child, index) => (
        <div className="json-pair" key={index}>
          <JsonProperty name={String(index)} value={child} depth={depth} isIndex />
        </div>
      ))}
    </div>
  );
}

function JsonProperty({
  name,
  value,
  depth,
  isIndex = false,
}: {
  name: string;
  value: unknown;
  depth: number;
  isIndex?: boolean;
}) {
  const keyClass = isIndex ? "json-key json-key-index" : "json-key";
  if (Array.isArray(value) || isRecord(value)) {
    return <JsonCollapsible name={name} value={value} depth={depth} keyClass={keyClass} />;
  }
  if (typeof value === "string" && (value.includes("\n") || value.length > JSON_INLINE_VALUE_MAX)) {
    return (
      <div className="json-row json-row-block">
        <span className={keyClass}>{name}</span>
        <pre className="json-string-block">{value}</pre>
      </div>
    );
  }
  return (
    <div className="json-row json-row-inline">
      <span className={keyClass}>{name}</span>
      <JsonScalar value={value} />
    </div>
  );
}

function JsonCollapsible({
  name,
  value,
  depth,
  keyClass,
}: {
  name: string;
  value: unknown[] | Record<string, unknown>;
  depth: number;
  keyClass: string;
}) {
  const [open, setOpen] = useState(depth < JSON_DEFAULT_EXPAND_DEPTH);
  const isArray = Array.isArray(value);
  const count = isArray ? value.length : Object.keys(value).length;
  const countLabel = isArray ? `Array(${count})` : `Object{${count}}`;
  const summary = isArray || open ? countLabel : jsonPreview(value, JSON_LIST_PREVIEW_MAX);
  return (
    <div className="json-node">
      <button
        type="button"
        className="json-node-header"
        aria-expanded={open}
        onClick={() => setOpen((previous) => !previous)}
      >
        {open ? (
          <ChevronDown size={13} strokeWidth={2.1} aria-hidden="true" />
        ) : (
          <ChevronRight size={13} strokeWidth={2.1} aria-hidden="true" />
        )}
        <span className={keyClass}>{name}</span>
        <span className="json-node-summary">{summary}</span>
      </button>
      {open ? (
        <div className="json-node-children">
          {isArray ? (
            <JsonArray value={value} depth={depth + 1} />
          ) : (
            <JsonObject value={value} depth={depth + 1} />
          )}
        </div>
      ) : null}
    </div>
  );
}

function JsonScalarBlock({ value }: { value: unknown }) {
  if (typeof value === "string" && (value.includes("\n") || value.length > JSON_INLINE_VALUE_MAX)) {
    return <pre className="json-string-block">{value}</pre>;
  }
  return (
    <div className="json-row json-row-inline">
      <JsonScalar value={value} />
    </div>
  );
}

function JsonScalar({ value }: { value: unknown }) {
  if (value === null || value === undefined) {
    return <span className="json-scalar json-scalar-null">null</span>;
  }
  if (typeof value === "boolean") {
    return <span className="json-scalar json-scalar-bool">{String(value)}</span>;
  }
  if (typeof value === "number") {
    return <span className="json-scalar json-scalar-number">{String(value)}</span>;
  }
  if (typeof value === "string") {
    if (value === "") {
      return <span className="json-scalar json-scalar-empty">(empty)</span>;
    }
    return <span className="json-scalar json-scalar-string">{value}</span>;
  }
  return <span className="json-scalar">{String(value)}</span>;
}

function jsonPreview(value: unknown, max: number): string {
  let text: string;
  if (Array.isArray(value)) {
    text = value.map((item) => jsonPreviewScalar(item)).join(", ");
  } else if (isRecord(value)) {
    text = Object.entries(value)
      .map(([key, child]) => `${key}: ${jsonPreviewScalar(child)}`)
      .join(", ");
  } else {
    text = jsonPreviewScalar(value);
  }
  return text.length > max ? `${text.slice(0, max)}…` : text;
}

function jsonPreviewScalar(value: unknown): string {
  if (value === null || value === undefined) {
    return "null";
  }
  if (Array.isArray(value)) {
    return `[${value.length}]`;
  }
  if (isRecord(value)) {
    return "{…}";
  }
  if (typeof value === "string") {
    const single = value.replace(/\s+/g, " ").trim();
    return single.length > JSON_PREVIEW_SCALAR_MAX
      ? `${single.slice(0, JSON_PREVIEW_SCALAR_MAX)}…`
      : single;
  }
  return String(value);
}

function ToolJsonBlock({
  label,
  value,
}: {
  label: string;
  value: unknown;
  theme?: AppTheme;
}) {
  return (
    <div className="tool-info-block">
      <div className="tool-info-label">{label}</div>
      <div className="tool-json-view">
        <JsonTree value={value} />
      </div>
    </div>
  );
}

function ToolResultBlock({ value, theme }: { value: string; theme: AppTheme }) {
  const parsed = parseJsonValue(value);
  if (parsed != null) {
    return <ToolJsonBlock label="Result" value={parsed} theme={theme} />;
  }
  return <ToolTextBlock label="Result" value={value} />;
}

function ToolTextBlock({ label, value }: { label: string; value: string }) {
  return (
    <div className="tool-info-block">
      <div className="tool-info-label">{label}</div>
      <pre className="timeline-pre max-h-72 overflow-auto whitespace-pre-wrap break-words text-xs leading-5">
        {value.trim() || "-"}
      </pre>
    </div>
  );
}

function prettyJson(value: unknown): string {
  return JSON.stringify(value, null, 2);
}

function parseJsonObject(value: string | null | undefined): Record<string, unknown> | null {
  const parsed = parseJsonValue(value);
  return isRecord(parsed) ? parsed : null;
}

function parseJsonValue(value: string | null | undefined): unknown | null {
  if (!value?.trim()) {
    return null;
  }
  try {
    return JSON.parse(value);
  } catch {
    return null;
  }
}

function usageFromValue(usage: unknown): UsageMetrics | null {
  if (!usage || typeof usage !== "object" || Array.isArray(usage)) {
    return null;
  }
  const row = usage as Record<string, unknown>;
  const profile = isRecord(row.profile) ? row.profile : row;
  const inputTokens = optionalNumber(row.input_tokens);
  const outputTokens = optionalNumber(row.output_tokens);
  const reportedTotalTokens = optionalNumber(row.total_tokens);
  const cachedInputTokens = optionalNumber(row.cached_input_tokens);
  const cacheCreationInputTokens = optionalNumber(row.cache_creation_input_tokens);
  const toolUsePromptTokens = optionalNumber(row.tool_use_prompt_tokens);
  const reasoningTokens = optionalNumber(row.reasoning_tokens);
  const reportedValues = [
    inputTokens,
    outputTokens,
    reportedTotalTokens,
    cachedInputTokens,
    cacheCreationInputTokens,
    toolUsePromptTokens,
    reasoningTokens,
  ];
  if (!reportedValues.some((value) => value != null && value !== 0)) {
    return null;
  }

  const totalTokens = reportedTotalTokens && reportedTotalTokens > 0
    ? reportedTotalTokens
    : (inputTokens ?? 0) + (outputTokens ?? 0);
  const maxContextTokens = optionalNumber(profile.max_context_tokens);
  const maxCompletionTokens = optionalNumber(profile.max_completion_tokens);
  const remainingContextTokens = maxContextTokens != null && maxContextTokens > 0
    ? Math.max(0, maxContextTokens - totalTokens)
    : undefined;
  const remainingContextPercent = remainingContextTokens != null && maxContextTokens != null
    ? (remainingContextTokens / maxContextTokens) * 100
    : undefined;
  const metrics: UsageMetrics = {
    inputTokens,
    outputTokens,
    totalTokens,
    cachedInputTokens,
    cacheCreationInputTokens,
    toolUsePromptTokens,
    reasoningTokens,
    maxContextTokens,
    maxCompletionTokens,
    remainingContextTokens,
    remainingContextPercent,
  };
  return metrics;
}

function optionalNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

function usagePercent(usage: UsageMetrics): number | null {
  if (usage.totalTokens != null && usage.maxContextTokens != null && usage.maxContextTokens > 0) {
    return (usage.totalTokens / usage.maxContextTokens) * 100;
  }
  if (usage.remainingContextPercent != null) {
    return Math.max(0, 100 - usage.remainingContextPercent);
  }
  return null;
}

function usageDetailRows(usage: UsageMetrics): Array<readonly [string, string]> {
  const percent = usagePercent(usage);
  const rows = [
    ["Context used", percent == null ? null : `${Math.round(percent * 10) / 10}%`],
    ["Input tokens", usage.inputTokens],
    ["Output tokens", usage.outputTokens],
    ["Reasoning tokens", usage.reasoningTokens],
    ["Cached input tokens", usage.cachedInputTokens],
    ["Cache creation input tokens", usage.cacheCreationInputTokens],
    ["Tool-use prompt tokens", usage.toolUsePromptTokens],
    ["Total tokens", usage.totalTokens],
    ["Max context tokens", usage.maxContextTokens],
    ["Max completion tokens", usage.maxCompletionTokens],
    ["Remaining context tokens", usage.remainingContextTokens],
    [
      "Remaining context",
      usage.remainingContextPercent == null
        ? null
        : `${Math.round(usage.remainingContextPercent * 10) / 10}%`,
    ],
  ] as const;
  return rows.flatMap(([label, value]) =>
    value == null
      ? []
      : [[label, typeof value === "number" ? value.toLocaleString() : value] as const],
  );
}

function createAttachmentId(): string {
  return typeof crypto !== "undefined" && "randomUUID" in crypto
    ? crypto.randomUUID()
    : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
}

function movePickerActiveIndex(current: number, itemCount: number, direction: -1 | 1): number {
  if (itemCount <= 0) {
    return 0;
  }
  const boundedCurrent = Math.min(Math.max(0, current), itemCount - 1);
  return (boundedCurrent + direction + itemCount) % itemCount;
}

function findComposerMention(
  text: string,
  caret: number,
): Omit<ComposerMentionState, "activeIndex"> | null {
  const prefix = text.slice(0, caret);
  const start = prefix.lastIndexOf("@");
  if (start < 0) {
    return null;
  }
  const preceding = start > 0 ? prefix[start - 1] : "";
  if (preceding && !/\s/.test(preceding)) {
    return null;
  }
  const query = prefix.slice(start + 1);
  if (/\s|@/.test(query)) {
    return null;
  }
  return { start, end: caret, query };
}

function buildComposerMentionOptions(
  query: string,
  includeProjects: boolean,
): ComposerMentionOption[] {
  const needle = query.trim().toLowerCase();
  return COMPOSER_CONTEXT_OPTIONS.filter(
    (option) =>
      (includeProjects || option.kind !== "project-picker") &&
      (!needle || `${option.label}\n${option.detail}`.toLowerCase().includes(needle)),
  );
}

function composerReferenceKey(reference: ComposerReference): string {
  return `${reference.kind}:${reference.sessionId || reference.path || reference.label}`;
}

function serializeReferences(references: ComposerReference[]): SendReference[] {
  return references.map(({ kind, label, sessionId, path }) => ({
    kind,
    label,
    sessionId,
    path,
  }));
}

function serializeProjectContext(project: ProjectContext | null): SendSessionContext | null {
  if (!project) {
    return null;
  }
  return {
    project:
      project.kind === "existing"
        ? { kind: "existing", projectId: project.projectId }
        : { kind: "draft", name: project.label, rootPath: project.path },
  };
}

async function serializeAttachments(
  attachments: ComposerAttachment[],
): Promise<SendAttachment[]> {
  const out: SendAttachment[] = [];
  for (const attachment of attachments) {
    if (attachment.source === "path") {
      out.push({
        kind: attachment.kind,
        source: attachment.source,
        label: attachment.label,
        mime: attachment.mime,
        path: attachment.path,
      });
      continue;
    }

    if (attachment.file) {
      out.push({
        kind: attachment.kind,
        source: attachment.source,
        label: attachment.label,
        mime: attachment.mime || attachment.file.type,
        dataBase64: await fileToBase64(attachment.file),
      });
    }
  }
  return out;
}

function fileToBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error ?? new Error("Failed to read attachment"));
    reader.onload = () => {
      const value = String(reader.result ?? "");
      const comma = value.indexOf(",");
      resolve(comma >= 0 ? value.slice(comma + 1) : value);
    };
    reader.readAsDataURL(file);
  });
}

function normalizeDialogPaths(value: string | string[] | null): string[] {
  if (Array.isArray(value)) {
    return value;
  }
  return value ? [value] : [];
}

function fileNameFromPath(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() || "attachment";
}

function projectNameFromPath(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() || path || "Project";
}

function formatFileSize(size: number): string {
  if (size < 1_024) {
    return `${size} B`;
  }
  if (size < 1_048_576) {
    return `${(size / 1_024).toFixed(1)} KB`;
  }
  if (size < 1_073_741_824) {
    return `${(size / 1_048_576).toFixed(1)} MB`;
  }
  return `${(size / 1_073_741_824).toFixed(1)} GB`;
}

function fileExtension(path: string): string {
  const name = fileNameFromPath(path);
  const index = name.lastIndexOf(".");
  return index >= 0 ? name.slice(index + 1).toLowerCase() : "";
}

function isImagePath(path: string): boolean {
  return ["png", "jpg", "jpeg", "webp", "gif", "svg"].includes(fileExtension(path));
}

function mimeFromPath(path: string): string | undefined {
  switch (fileExtension(path)) {
    case "png":
      return "image/png";
    case "jpg":
    case "jpeg":
      return "image/jpeg";
    case "webp":
      return "image/webp";
    case "gif":
      return "image/gif";
    case "svg":
      return "image/svg+xml";
    case "pdf":
      return "application/pdf";
    case "txt":
      return "text/plain";
    case "md":
      return "text/markdown";
    default:
      return undefined;
  }
}

function revokeAttachmentPreview(attachment: ComposerAttachment) {
  if (attachment.previewUrl) {
    URL.revokeObjectURL(attachment.previewUrl);
  }
}

function parseNonNegativeInt(value: string): number {
  const parsed = Number.parseInt(value.trim(), 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : 0;
}

function parseOptionalPositiveInt(value: string): number | null {
  const parsed = Number.parseInt(value.trim(), 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
}

function parseOptionalNonNegativeInt(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) {
    return null;
  }
  const parsed = Number.parseInt(trimmed, 10);
  return Number.isFinite(parsed) && parsed >= 0 ? parsed : null;
}

function parseOptionalFloat(value: string): number | null {
  const trimmed = value.trim();
  if (!trimmed) {
    return null;
  }
  const parsed = Number.parseFloat(trimmed);
  return Number.isFinite(parsed) ? parsed : null;
}

function formatTokenLimitInput(value: number | null | undefined): string {
  return value != null && value > 0 ? String(value) : "";
}

function formatOptionalTokenLimit(value: number | null | undefined): string {
  return value != null && value > 0 ? value.toLocaleString() : "auto";
}

function normalizeMcpTransport(value: string): string {
  const normalized = value.trim();
  if (normalized === "http" || normalized === "streamable-http") {
    return "streamable_http";
  }
  if (normalized === "streamable_http" || normalized === "command") {
    return normalized;
  }
  return "stdio";
}

function formatAgentKindLabel(value: string): string {
  switch (value) {
    case "main":
      return "Main";
    case "sub":
      return "Sub";
    case "recovery":
      return "Recovery";
    default:
      return value;
  }
}

function toolSummaryLabel(content: string): string {
  const trimmed = content.trim();
  if (!trimmed) {
    return "Tool";
  }
  if (trimmed === "pfs") {
    return "terminal";
  }

  // Strip the synthetic `[tool call] name(args)` / `[tool call] name`
  // label the sidecar attaches to tool timeline rows so the summary
  // line shows the actual tool name (e.g. `read_file`) instead of the
  // bookkeeping prefix. Anything else is passed through unchanged.
  const stripped = trimmed.match(/^\[tool call\]\s*(.*)$/i);
  if (stripped) {
    const inner = stripped[1].trim();
    if (inner) {
      return inner.length > 80 ? `${inner.slice(0, 80)}...` : inner;
    }
  }

  return trimmed.length > 80 ? `${trimmed.slice(0, 80)}...` : trimmed;
}

function userContentPartsFromMetadata(
  metadata: Record<string, unknown> | null | undefined,
): UserContentRenderPart[] | null {
  const input = metadata?.input;
  const values = normalizeUserContentValues(input);
  const parts = values
    .map(parseUserContentPart)
    .filter((part): part is UserContentRenderPart => part != null);

  return parts.length > 0 ? parts : null;
}

function normalizeUserContentValues(value: unknown): unknown[] {
  if (Array.isArray(value)) {
    return value;
  }
  if (isRecord(value)) {
    const content = value.content;
    if (!asString(value.type) && Array.isArray(content)) {
      return content;
    }
    const items = value.items;
    if (!asString(value.type) && Array.isArray(items)) {
      return items;
    }
    return [value];
  }
  if (typeof value === "string" && value.trim()) {
    return [value];
  }
  return [];
}

function parseUserContentPart(value: unknown): UserContentRenderPart | null {
  if (typeof value === "string") {
    return { kind: "text", text: value, raw: value };
  }
  if (!isRecord(value)) {
    return null;
  }

  const type = asString(value.type)?.toLowerCase();
  if (!type) {
    const text = extractTextContent(value);
    return text
      ? { kind: "text", text, imageMeta: parseImageAttachmentMeta(text), raw: value }
      : null;
  }

  if (type === "text") {
    const text = extractTextContent(value);
    return text
      ? { kind: "text", text, imageMeta: parseImageAttachmentMeta(text), raw: value }
      : null;
  }

  if (type === "image") {
    const mediaType = asString(value.media_type);
    const source = sourceFromDocumentData(value.data, "image", mediaType);
    return {
      kind: "image",
      src: source.src,
      label: source.label ?? mediaLabel("Image", mediaType, source.src),
      mediaType,
      raw: value,
    };
  }

  if (type === "audio") {
    const mediaType = asString(value.media_type);
    const source = sourceFromDocumentData(value.data, "audio", mediaType);
    return {
      kind: "audio",
      src: source.src,
      label: source.label ?? mediaLabel("Audio", mediaType, source.src),
      mediaType,
      raw: value,
    };
  }

  if (type === "video") {
    const mediaType = asString(value.media_type);
    const source = sourceFromDocumentData(value.data, "video", mediaType);
    return {
      kind: "video",
      src: source.src,
      label: source.label ?? mediaLabel("Video", mediaType, source.src),
      mediaType,
      raw: value,
    };
  }

  if (type === "document") {
    const mediaType = asString(value.media_type);
    const source = sourceFromDocumentData(value.data, "document", mediaType);
    return {
      kind: "document",
      src: source.src,
      text: source.text,
      label: source.label ?? mediaLabel("File", mediaType, source.src),
      mediaType,
      raw: value,
    };
  }

  if (type === "toolresult" || type === "tool_result") {
    return {
      kind: "other",
      label: "Tool result",
      text: stringifyJson(value.content ?? value),
      raw: value,
    };
  }

  return {
    kind: "other",
    label: type,
    text: stringifyJson(value),
    raw: value,
  };
}

function extractTextContent(value: Record<string, unknown>): string | null {
  const text = asString(value.text);
  if (text != null) {
    return text;
  }

  const content = value.content;
  if (typeof content === "string") {
    return content;
  }
  if (isRecord(content)) {
    return asString(content.text) ?? null;
  }
  return null;
}

function sourceFromDocumentData(
  data: unknown,
  kind: "image" | "audio" | "video" | "document",
  mediaType?: string,
): { src?: string; text?: string; label?: string } {
  if (typeof data === "string") {
    if (isUrlLike(data) || data.startsWith("data:")) {
      return { src: data, label: fileNameFromSource(data) };
    }
    if (kind === "document") {
      return { text: data, label: "Inline document" };
    }
    return { src: dataUrlForMedia(kind, mediaType, data), label: `Inline ${kind}` };
  }

  if (!isRecord(data)) {
    return {};
  }

  const dataType = asString(data.type)?.toLowerCase();
  const value = asString(data.value) ?? asString(data.url) ?? asString(data.data);
  if (!value) {
    return {};
  }

  if (dataType === "url") {
    return { src: value, label: fileNameFromSource(value) };
  }
  if (dataType === "fileid" || dataType === "file_id") {
    return { label: value };
  }
  if (dataType === "base64") {
    return { src: dataUrlForMedia(kind, mediaType, value), label: `Inline ${kind}` };
  }
  if (dataType === "string") {
    return kind === "document"
      ? { text: value, label: "Inline document" }
      : { src: dataUrlForMedia(kind, mediaType, value), label: `Inline ${kind}` };
  }

  return { label: value };
}

function dataUrlForMedia(
  kind: "image" | "audio" | "video" | "document",
  mediaType: string | undefined,
  base64: string,
): string {
  return `data:${mimeTypeForMedia(kind, mediaType)};base64,${base64}`;
}

function mimeTypeForMedia(
  kind: "image" | "audio" | "video" | "document",
  mediaType: string | undefined,
): string {
  const normalized = mediaType?.trim().toLowerCase();
  if (normalized?.includes("/")) {
    return normalized;
  }
  if (!normalized) {
    if (kind === "document") {
      return "application/octet-stream";
    }
    return `${kind}/*`;
  }

  const subtype = normalized === "jpg" ? "jpeg" : normalized;
  if (kind === "document") {
    if (subtype === "pdf") {
      return "application/pdf";
    }
    if (subtype === "txt" || subtype === "text" || subtype === "plain") {
      return "text/plain";
    }
    return `application/${subtype}`;
  }
  return `${kind}/${subtype}`;
}

function mediaLabel(prefix: string, mediaType?: string, src?: string): string {
  return fileNameFromSource(src) ?? (mediaType ? `${prefix} (${mediaType})` : prefix);
}

function fileNameFromSource(src: string | undefined): string | undefined {
  if (!src) {
    return undefined;
  }
  try {
    const url = new URL(src);
    const pathname = decodeURIComponent(url.pathname.replace(/\\/g, "/"));
    const name = pathname.split("/").filter(Boolean).pop();
    return name || url.hostname || src;
  } catch {
    const normalized = src.replace(/\\/g, "/");
    return normalized.split("/").filter(Boolean).pop() || src;
  }
}

function isUrlLike(value: string): boolean {
  return /^(https?:|file:|asset:|tauri:)/i.test(value);
}

function parseImageAttachmentMeta(text: string): ImageAttachmentMeta | undefined {
  const prefix = "Dolores image attachment:";
  const trimmed = text.trim();
  if (!trimmed.startsWith(prefix)) {
    return undefined;
  }

  try {
    const value = JSON.parse(trimmed.slice(prefix.length).trim());
    if (!isRecord(value)) {
      return undefined;
    }
    return {
      imageId: asString(value.image_id),
      label: asString(value.label),
      mime: asString(value.mime),
      source: asString(value.source),
      sourceKind: asString(value.source_kind),
      status: asString(value.status),
      origin: asString(value.origin),
      toolName: asString(value.tool_name),
      toolCallId: asString(value.tool_call_id),
      description: asString(value.description),
    };
  } catch {
    return undefined;
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function asString(value: unknown): string | undefined {
  return typeof value === "string" ? value : undefined;
}

function stringifyJson(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

function EmptyState({ text }: { text: string }) {
  return (
    <div className="rounded border border-dashed border-zinc-800 px-3 py-8 text-center text-sm text-zinc-500">
      {text}
    </div>
  );
}

function resizeComposerTextarea(textarea: HTMLTextAreaElement | null) {
  if (!textarea) {
    return;
  }
  textarea.style.height = "0px";
  const contentHeight = textarea.scrollHeight;
  const nextHeight = Math.min(
    COMPOSER_MAX_HEIGHT,
    Math.max(COMPOSER_MIN_HEIGHT, contentHeight),
  );
  textarea.style.height = `${nextHeight}px`;
  textarea.style.overflowY = contentHeight > COMPOSER_MAX_HEIGHT ? "auto" : "hidden";
}

function MarkdownContent({
  value,
  muted = false,
}: {
  value: string;
  muted?: boolean;
}) {
  const rootRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const root = rootRef.current;
    if (!root) {
      return;
    }
    renderMathInElement(root, {
      delimiters: [
        { left: "$$", right: "$$", display: true },
        { left: "\\[", right: "\\]", display: true },
        { left: "\\(", right: "\\)", display: false },
        { left: "$", right: "$", display: false },
      ],
      ignoredTags: ["script", "noscript", "style", "textarea", "pre", "code"],
      throwOnError: false,
    });
  }, [value]);

  return (
    <div ref={rootRef} className={muted ? "markdown-content is-muted" : "markdown-content"}>
      <ReactMarkdown
        components={{
          a: ({ children, href }) => (
            <a
              href={href}
              rel="noreferrer"
              target="_blank"
              onClick={(event) => {
                event.preventDefault();
                if (href) {
                  void openMarkdownLink(href);
                }
              }}
            >
              {children}
            </a>
          ),
          pre: ({ children }) => <MarkdownCodeBlock>{children}</MarkdownCodeBlock>,
        }}
        remarkPlugins={[remarkGfm]}
      >
        {value}
      </ReactMarkdown>
    </div>
  );
}

function MarkdownCodeBlock({ children }: { children?: ReactNode }) {
  const [copyStatus, setCopyStatus] = useState<"idle" | "copied" | "failed">("idle");
  const resetTimerRef = useRef<number | null>(null);
  const code = markdownNodeText(children).replace(/\n$/, "");
  const language = markdownCodeLanguage(children);

  useEffect(() => {
    return () => {
      if (resetTimerRef.current != null) {
        window.clearTimeout(resetTimerRef.current);
      }
    };
  }, []);

  async function copyCode(event: ReactMouseEvent<HTMLButtonElement>) {
    event.preventDefault();
    event.stopPropagation();
    const copied = await copyTextToClipboard(code);
    setCopyStatus(copied ? "copied" : "failed");
    if (resetTimerRef.current != null) {
      window.clearTimeout(resetTimerRef.current);
    }
    resetTimerRef.current = window.setTimeout(() => {
      setCopyStatus("idle");
      resetTimerRef.current = null;
    }, 1_800);
  }

  const feedback =
    copyStatus === "copied" ? "Code copied" : copyStatus === "failed" ? "Copy failed" : "Copy code";

  return (
    <div className="markdown-code-block">
      {language ? <span className="markdown-code-language">{language}</span> : null}
      <button
        type="button"
        className={`markdown-code-copy markdown-code-copy-${copyStatus}`}
        title={feedback}
        aria-label={feedback}
        disabled={!code.trim()}
        onClick={(event) => void copyCode(event)}
      >
        {copyStatus === "copied" ? (
          <Check size={13} aria-hidden="true" />
        ) : copyStatus === "failed" ? (
          <CircleAlert size={13} aria-hidden="true" />
        ) : (
          <Copy size={13} aria-hidden="true" />
        )}
        <span className="sr-only" aria-live="polite">
          {feedback}
        </span>
      </button>
      <pre>{children}</pre>
    </div>
  );
}

function markdownNodeText(node: ReactNode): string {
  if (typeof node === "string" || typeof node === "number") {
    return String(node);
  }
  if (Array.isArray(node)) {
    return node.map(markdownNodeText).join("");
  }
  if (isValidElement<{ children?: ReactNode }>(node)) {
    return markdownNodeText(node.props.children);
  }
  return "";
}

function markdownCodeLanguage(node: ReactNode): string {
  if (Array.isArray(node)) {
    for (const child of node) {
      const language = markdownCodeLanguage(child);
      if (language) {
        return language;
      }
    }
    return "";
  }
  if (!isValidElement<{ className?: string; children?: ReactNode }>(node)) {
    return "";
  }
  const languageClass = node.props.className
    ?.split(/\s+/)
    .find((className) => className.startsWith("language-"));
  return languageClass?.slice("language-".length) || markdownCodeLanguage(node.props.children);
}

async function openMarkdownLink(href: string) {
  try {
    await openUrl(href);
  } catch (caught) {
    console.warn("failed to open markdown link", caught);
  }
}

async function copyTextToClipboard(text: string): Promise<boolean> {
  if (!text.trim()) {
    return false;
  }
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const textarea = document.createElement("textarea");
    textarea.value = text;
    textarea.setAttribute("readonly", "true");
    textarea.style.position = "fixed";
    textarea.style.left = "-9999px";
    try {
      document.body.appendChild(textarea);
      textarea.select();
      return document.execCommand("copy");
    } catch {
      return false;
    } finally {
      textarea.remove();
    }
  }
}

async function copyImageToClipboard(src: string, imageElement: HTMLImageElement | null) {
  if (!navigator.clipboard?.write || typeof ClipboardItem === "undefined") {
    throw new Error("Image clipboard is not supported in this webview.");
  }

  const blob = await imageBlobForClipboard(src, imageElement);
  await navigator.clipboard.write([
    new ClipboardItem({
      [blob.type || "image/png"]: blob,
    }),
  ]);
}

async function imageBlobForClipboard(
  src: string,
  imageElement: HTMLImageElement | null,
): Promise<Blob> {
  if (imageElement?.complete && imageElement.naturalWidth > 0 && imageElement.naturalHeight > 0) {
    try {
      return await imageElementToPngBlob(imageElement);
    } catch (caught) {
      console.warn("failed to copy rendered image via canvas", caught);
    }
  }

  const response = await fetch(src);
  if (!response.ok) {
    throw new Error(`Failed to load image: ${response.status}`);
  }
  const blob = await response.blob();
  if (blob.type === "image/png") {
    return blob;
  }

  try {
    return await blobToPngBlob(blob);
  } catch (caught) {
    console.warn("failed to convert image blob to png", caught);
    if (blob.type.startsWith("image/")) {
      return blob;
    }
    throw caught;
  }
}

function imageElementToPngBlob(imageElement: HTMLImageElement): Promise<Blob> {
  const canvas = document.createElement("canvas");
  canvas.width = imageElement.naturalWidth;
  canvas.height = imageElement.naturalHeight;
  const context = canvas.getContext("2d");
  if (!context) {
    throw new Error("Canvas is unavailable.");
  }
  context.drawImage(imageElement, 0, 0);
  return canvasToPngBlob(canvas);
}

async function blobToPngBlob(blob: Blob): Promise<Blob> {
  const url = URL.createObjectURL(blob);
  try {
    const image = await loadImage(url);
    return await imageElementToPngBlob(image);
  } finally {
    URL.revokeObjectURL(url);
  }
}

function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const image = new window.Image();
    image.onload = () => resolve(image);
    image.onerror = () => reject(new Error("Failed to decode image."));
    image.src = src;
  });
}

function canvasToPngBlob(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (blob) {
        resolve(blob);
      } else {
        reject(new Error("Failed to encode image."));
      }
    }, "image/png");
  });
}

function normalizeStatus(status: string): SessionStatus {
  return status in statusLabels ? (status as SessionStatus) : "unknown";
}

function normalizeAgentLiveStatus(status: string | null | undefined): AgentLiveStatus {
  return status === "alive" ? "alive" : "dead";
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function agentRunErrorMessage(error: AgentRunError): string {
  switch (error.type) {
    case "contextLimitExceeded": {
      const usage = error.estimatedTokens != null
        ? `Estimated ${error.estimatedTokens.toLocaleString()} tokens`
        : "The provider rejected the current context";
      const limit = error.limitTokens != null
        ? `; limit ${error.limitTokens.toLocaleString()} tokens`
        : "";
      const origin = error.origin ? ` (${error.origin})` : "";
      const detail = error.detail?.replace(/^,\s*detail=/, "").trim();
      return `Context limit exceeded${origin}. ${usage}${limit}.${detail ? `\n${detail}` : ""}`;
    }
    case "maxTurnsIllegal":
      return `Invalid agent turn limit: ${error.message}`;
    case "completionError":
      return `Model request failed: ${error.message}`;
    case "prepareError":
      return `Failed to prepare the request: ${error.message}`;
    case "logMessageError":
    case "updateLastExtDataError":
      return `Failed to save the conversation: ${error.message}`;
    case "addUserMessageError":
    case "addSyntheticUserMessageError":
      return `Failed to update the conversation context: ${error.message}`;
    case "streamCancel":
      return "";
  }
}

function formatDateTime(value: string): string {
  if (!value.trim()) {
    return "";
  }

  const date = new Date(value);
  if (Number.isNaN(date.getTime())) {
    return value;
  }

  return new Intl.DateTimeFormat(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  }).format(date);
}
