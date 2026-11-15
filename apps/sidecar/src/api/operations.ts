import type {
  AnswerAgentInputParameters,
  CancelAgentInputParameters,
  CreateProjectParameters,
  DeleteMcpServerParameters,
  DeleteModelParameters,
  DeleteProviderParameters,
  DeleteRuleParameters,
  DeleteSessionParameters,
  DeleteSessionResourceRuleParameters,
  GetAgentPlanParameters,
  GetSessionModelSettingsParameters,
  GetSessionResourceSettingsParameters,
  InstallMcpServerParameters,
  InterruptSessionParameters,
  ListChildSessionsParameters,
  ListPendingAgentInputParameters,
  ListReferenceDirectoryParameters,
  ListSessionReferencesParameters,
  ListSessionsParameters,
  LoadSessionStreamPreviewParameters,
  LoadSessionSummaryParameters,
  LoadSessionTimelineParameters,
  LoadSessionTimelineBeforeParameters,
  LoadSessionTimelineEntriesParameters,
  LoadSubagentTimelineParameters,
  LoadToolCallParameters,
  NormalizeConfigPathParameters,
  RenameSessionParameters,
  ReportFrontendErrorParameters,
  ResumeSessionParameters,
  SaveConfigSettingsParameters,
  SaveCoreConfigParameters,
  SaveDesktopSettingsParameters,
  SaveMcpServerParameters,
  SaveModelParameters,
  SaveProviderParameters,
  SaveRuleParameters,
  SaveSessionModelSettingsParameters,
  SaveSessionResourceRuleParameters,
  SendUserInputParameters,
  SetDefaultModelParameters,
  SetMcpServerEnabledParameters,
  StopSessionParameters,
  TestMcpServerParameters,
  TruncateConversationParameters,
} from "./contracts/requests";
import { apiRequest } from "./client";
import type { SessionSummary } from "./contracts/sessions";
import type { SessionPage } from "./contracts/sessions";
import type { ChildSessionPage } from "./contracts/sessions";
import type { AgentInputRequest } from "./contracts/sessions";
import type { ChatPage } from "./contracts/chat";
import type { ChatTimelinePage } from "./contracts/chat";
import type { ChatTimelineEntry } from "./contracts/chat";
import type { ToolCall } from "./contracts/chat";
import type { ProjectSummary } from "./contracts/sessions";
import type { SessionReferencePage } from "./contracts/composer";
import type { ReferenceDirectoryPage } from "./contracts/composer";
import type { SendUserInputResponse } from "./contracts/composer";
import type { SessionModelSettings } from "./contracts/settings";
import type { DeleteSessionResult } from "./contracts/sessions";
import type { SettingsOverview } from "./contracts/settings";
import type { SessionResourceSettings } from "./contracts/settings";
import type { TestMcpServerTool } from "./contracts/settings";

import type { AgentPlan } from "../app/agentPlanState";
import type { StreamPreview } from "../app/streamPreviewState";
export const api = {
  fileChanges: (parameters: { sessionId: string; runIds: string[] }) =>
    apiRequest<import("./contracts/fileChanges").RunFileChanges[]>(
      "file_changes",
      parameters,
    ),
  fileChangeDiff: (parameters: {
    sessionId: string;
    runId: string;
    path: string;
  }) =>
    apiRequest<import("./contracts/fileChanges").FileDiff>(
      "file_change_diff",
      parameters,
    ),
  agentDirectory: (parameters: { sessionId: string; scopeId?: string }) =>
    apiRequest<import("./contracts/agents").AgentDirectory | null>(
      "agent_directory",
      parameters,
    ),
  agentOverview: (request: import("./contracts/agents").AgentOverviewRequest) =>
    apiRequest<import("./contracts/agents").AgentOverview>("agent_overview", {
      request,
    }),
  agentConversation: (parameters: {
    sessionId: string;
    cursor: string | null;
    known?: import("./contracts/chat").ConversationSnapshot;
  }) =>
    apiRequest<{
      snapshot: import("./contracts/chat").ConversationSnapshot;
      timeline: import("./contracts/chat").ChatTimelinePage | null;
      preview: import("../app/streamPreviewState").StreamPreview;
    }>("agent_conversation", parameters),
  agentDelivery: (parameters: { sessionId: string; messageId: string }) =>
    apiRequest<import("./contracts/agents").AgentDelivery | null>(
      "agent_delivery",
      parameters,
    ),
  getSessionBrowser: (parameters: { sessionId: string }) =>
    apiRequest<import("./contracts/browser").SessionBrowserState>(
      "get_session_browser",
      parameters,
    ),
  showSessionBrowser: (parameters: { sessionId: string }) =>
    apiRequest<import("./contracts/browser").SessionBrowserState>(
      "show_session_browser",
      parameters,
    ),
  closeSessionBrowser: (parameters: { sessionId: string }) =>
    apiRequest<import("./contracts/browser").SessionBrowserState>(
      "close_session_browser",
      parameters,
    ),
  getAgentRun: (parameters: { request: { sessionId: string } }) =>
    apiRequest<import("./contracts/agent").RunSnapshot | null>(
      "get_agent_run",
      parameters,
    ),
  resolveInput: (parameters: {
    request: { sessionId?: string; commandKey: string };
  }) =>
    apiRequest<import("./contracts/agent").InputResolution | null>(
      "resolve_input",
      parameters,
    ),
  getToolRuntimeState: (parameters: { sessionId: string }) =>
    apiRequest<import("./contracts/runtime").ToolRuntimeState | null>(
      "get_tool_runtime_state",
      parameters,
    ),
  answerAgentInput: (parameters: AnswerAgentInputParameters): Promise<void> =>
    apiRequest<void>("answer_agent_input", parameters),
  cancelAgentInput: (parameters: CancelAgentInputParameters): Promise<void> =>
    apiRequest<void>("cancel_agent_input", parameters),
  createProject: (
    parameters: CreateProjectParameters,
  ): Promise<ProjectSummary> =>
    apiRequest<ProjectSummary>("create_project", parameters),
  deleteMcpServer: (
    parameters: DeleteMcpServerParameters,
  ): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("delete_mcp_server", parameters),
  deleteModel: (parameters: DeleteModelParameters): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("delete_model", parameters),
  deleteProvider: (
    parameters: DeleteProviderParameters,
  ): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("delete_provider", parameters),
  deleteRule: (parameters: DeleteRuleParameters): Promise<void> =>
    apiRequest<void>("delete_rule", parameters),
  deleteSession: (
    parameters: DeleteSessionParameters,
  ): Promise<DeleteSessionResult> =>
    apiRequest<DeleteSessionResult>("delete_session", parameters),
  deleteSessionResourceRule: (
    parameters: DeleteSessionResourceRuleParameters,
  ): Promise<SessionResourceSettings> =>
    apiRequest<SessionResourceSettings>(
      "delete_session_resource_rule",
      parameters,
    ),
  getAgentPlan: (
    parameters: GetAgentPlanParameters,
  ): Promise<AgentPlan | null> =>
    apiRequest<AgentPlan | null>("get_agent_plan", parameters),
  getSessionModelSettings: (
    parameters: GetSessionModelSettingsParameters,
  ): Promise<SessionModelSettings> =>
    apiRequest<SessionModelSettings>("get_session_model_settings", parameters),
  getSessionResourceSettings: (
    parameters: GetSessionResourceSettingsParameters,
  ): Promise<SessionResourceSettings> =>
    apiRequest<SessionResourceSettings>(
      "get_session_resource_settings",
      parameters,
    ),
  installMcpServer: (
    parameters: InstallMcpServerParameters,
  ): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("install_mcp_server", parameters),
  interruptSession: (
    parameters: InterruptSessionParameters,
  ): Promise<import("./contracts/agent").StopReceipt> =>
    apiRequest<import("./contracts/agent").StopReceipt>(
      "interrupt_session",
      parameters,
    ),
  listChildSessions: (
    parameters: ListChildSessionsParameters,
  ): Promise<ChildSessionPage> =>
    apiRequest<ChildSessionPage>("list_child_sessions", parameters),
  listPendingAgentInput: (
    parameters: ListPendingAgentInputParameters,
  ): Promise<AgentInputRequest[]> =>
    apiRequest<AgentInputRequest[]>("list_pending_agent_input", parameters),
  listProjects: (): Promise<ProjectSummary[]> =>
    apiRequest<ProjectSummary[]>("list_projects"),
  listReferenceDirectory: (
    parameters: ListReferenceDirectoryParameters,
  ): Promise<ReferenceDirectoryPage> =>
    apiRequest<ReferenceDirectoryPage>("list_reference_directory", parameters),
  listSessionReferences: (
    parameters: ListSessionReferencesParameters,
  ): Promise<SessionReferencePage> =>
    apiRequest<SessionReferencePage>("list_session_references", parameters),
  listSessions: (parameters: ListSessionsParameters): Promise<SessionPage> =>
    apiRequest<SessionPage>("list_sessions", parameters),
  loadSessionPageSize: (): Promise<number> =>
    apiRequest<number>("load_session_page_size"),
  loadSessionStreamPreview: (
    parameters: LoadSessionStreamPreviewParameters,
  ): Promise<StreamPreview> =>
    apiRequest<StreamPreview>("load_session_stream_preview", parameters),
  loadSessionSummary: (
    parameters: LoadSessionSummaryParameters,
  ): Promise<SessionSummary> =>
    apiRequest<SessionSummary>("load_session_summary", parameters),
  loadSessionTimeline: (
    parameters: LoadSessionTimelineParameters,
  ): Promise<ChatTimelinePage> =>
    apiRequest<ChatTimelinePage>("load_session_timeline", parameters),
  loadSessionTimelineBefore: (
    parameters: LoadSessionTimelineBeforeParameters,
  ): Promise<ChatTimelinePage> =>
    apiRequest<ChatTimelinePage>("load_session_timeline_before", parameters),
  loadSessionTimelineEntries: (
    parameters: LoadSessionTimelineEntriesParameters,
  ): Promise<ChatTimelineEntry[]> =>
    apiRequest<ChatTimelineEntry[]>(
      "load_session_timeline_entries",
      parameters,
    ),
  loadSettingsOverview: (): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("load_settings_overview"),
  loadSubagentTimeline: (
    parameters: LoadSubagentTimelineParameters,
  ): Promise<ChatPage> =>
    apiRequest<ChatPage>("load_subagent_timeline", parameters),
  loadToolCall: (
    parameters: LoadToolCallParameters,
  ): Promise<ToolCall | null> =>
    apiRequest<ToolCall | null>("load_tool_call", parameters),
  normalizeConfigPath: (
    parameters: NormalizeConfigPathParameters,
  ): Promise<string> => apiRequest<string>("normalize_config_path", parameters),

  renameSession: (parameters: RenameSessionParameters): Promise<void> =>
    apiRequest<void>("rename_session", parameters),
  reportFrontendError: (
    parameters: ReportFrontendErrorParameters,
  ): Promise<void> => apiRequest<void>("report_frontend_error", parameters),
  resumeSession: (parameters: ResumeSessionParameters): Promise<void> =>
    apiRequest<void>("resume_session", parameters),
  saveConfigSettings: (
    parameters: SaveConfigSettingsParameters,
  ): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("save_config_settings", parameters),
  saveCoreConfig: (
    parameters: SaveCoreConfigParameters,
  ): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("save_core_config", parameters),
  saveDesktopSettings: (
    parameters: SaveDesktopSettingsParameters,
  ): Promise<void> => apiRequest<void>("save_desktop_settings", parameters),
  saveMcpServer: (
    parameters: SaveMcpServerParameters,
  ): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("save_mcp_server", parameters),
  saveModel: (parameters: SaveModelParameters): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("save_model", parameters),
  saveProvider: (
    parameters: SaveProviderParameters,
  ): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("save_provider", parameters),
  saveRule: (parameters: SaveRuleParameters): Promise<void> =>
    apiRequest<void>("save_rule", parameters),
  saveSessionModelSettings: (
    parameters: SaveSessionModelSettingsParameters,
  ): Promise<SessionModelSettings> =>
    apiRequest<SessionModelSettings>("save_session_model_settings", parameters),
  saveSessionResourceRule: (
    parameters: SaveSessionResourceRuleParameters,
  ): Promise<SessionResourceSettings> =>
    apiRequest<SessionResourceSettings>(
      "save_session_resource_rule",
      parameters,
    ),
  sendUserInput: (
    parameters: SendUserInputParameters,
  ): Promise<SendUserInputResponse> =>
    apiRequest<SendUserInputResponse>("send_user_input", parameters),
  setDefaultModel: (
    parameters: SetDefaultModelParameters,
  ): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("set_default_model", parameters),
  setMcpServerEnabled: (
    parameters: SetMcpServerEnabledParameters,
  ): Promise<SettingsOverview> =>
    apiRequest<SettingsOverview>("set_mcp_server_enabled", parameters),
  stopSession: (parameters: StopSessionParameters): Promise<void> =>
    apiRequest<void>("stop_session", parameters),
  testMcpServer: (
    parameters: TestMcpServerParameters,
  ): Promise<TestMcpServerTool[]> =>
    apiRequest<TestMcpServerTool[]>("test_mcp_server", parameters),
  truncateConversation: (
    parameters: TruncateConversationParameters,
  ): Promise<ChatPage> =>
    apiRequest<ChatPage>("truncate_conversation", parameters),
};
