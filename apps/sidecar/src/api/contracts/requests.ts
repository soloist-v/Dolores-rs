/** Request DTOs and command parameters shared by transports. */
import type { SaveConfigSettingsRequest } from "./settings";
import type { SaveCoreConfigRequest } from "./settings";
import type { SaveDesktopSettingsRequest } from "./settings";
import type { SaveMcpServerRequest } from "./settings";
import type { SaveModelRequest } from "./settings";
import type { SaveProviderRequest } from "./settings";
import type { SendSessionContext } from "./composer";
import type { PersistedSidecarWindowState } from "../../platform/contracts";

export type AcquireWorkspaceIconRequest = { source: string; value: string };
export type AcquireWorkspaceOpenerIconParameters = {
  request: AcquireWorkspaceIconRequest;
};
export type AnswerAgentInputRequest = {
  sessionId: string;
  requestId: string;
  answer: unknown;
};
export type AnswerAgentInputParameters = { request: AnswerAgentInputRequest };
export type AgentInputActionRequest = { sessionId: string; requestId: string };
export type CancelAgentInputParameters = { request: AgentInputActionRequest };
export type CreateProjectRequest = { name: string; rootPath: string };
export type CreateProjectParameters = { request: CreateProjectRequest };
export type DeleteMcpServerRequest = { id: string };
export type DeleteMcpServerParameters = { request: DeleteMcpServerRequest };
export type DeleteModelRequest = { id: string };
export type DeleteModelParameters = { request: DeleteModelRequest };
export type DeleteProviderRequest = { id: string };
export type DeleteProviderParameters = { request: DeleteProviderRequest };
export type DeleteRuleRequest = { id: number };
export type DeleteRuleParameters = { request: DeleteRuleRequest };
export type DeleteSessionRequest = {
  sessionId: string;
  deleteWorkspace: boolean;
};
export type DeleteSessionParameters = { request: DeleteSessionRequest };
export type DeleteSessionResourceRuleRequest = {
  sessionId: string;
  resourceKind: string;
  targetId: string;
};
export type DeleteSessionResourceRuleParameters = {
  request: DeleteSessionResourceRuleRequest;
};
export type SessionActionRequest = { sessionId: string };
export type GetAgentPlanParameters = { request: SessionActionRequest };
export type GetSessionModelSettingsParameters = {
  request: SessionActionRequest;
};
export type GetSessionResourceSettingsParameters = {
  request: SessionActionRequest;
};
export type InstallMcpServerRequest = { pkgPath: string };
export type InstallMcpServerParameters = { request: InstallMcpServerRequest };

export type InterruptSessionParameters = {
  request: { sessionId: string; runId: string };
};
export type ListChildSessionsRequest = {
  parentId: string;
  offset?: number | null;
  limit?: number | null;
};
export type ListChildSessionsParameters = { request: ListChildSessionsRequest };
export type ListPendingAgentInputParameters = { request: SessionActionRequest };
export type ListReferenceDirectoryRequest = {
  path?: string | null;
  offset?: number | null;
  limit?: number | null;
};
export type ListReferenceDirectoryParameters = {
  request: ListReferenceDirectoryRequest;
};
export type ListSessionReferencesRequest = {
  query?: string | null;
  offset?: number | null;
  limit?: number | null;
  excludeSessionIds: string[];
};
export type ListSessionReferencesParameters = {
  request: ListSessionReferencesRequest;
};
export type ListSessionsRequest = {
  offset?: number | null;
  limit?: number | null;
  query?: string | null;
  projectId?: string | null;
};
export type ListSessionsParameters = { request: ListSessionsRequest };
export type LoadSessionStreamPreviewParameters = {
  sessionId: string;
  cursor?: string | null;
};
export type LoadSessionSummaryParameters = { sessionId: string };
export type ConversationWatermark = { generation: string; commitSeq: number };
export type LoadSessionTimelineParameters = {
  sessionId: string;
  minimum?: ConversationWatermark;
};
export type LoadSessionTimelineBeforeParameters = {
  minimum?: ConversationWatermark;
  sessionId: string;
  beforeCursor: string;
};
export type LoadTimelineEntriesRequest = {
  sessionId: string;
  conversationIds: number[];
};
export type LoadSessionTimelineEntriesParameters = {
  request: LoadTimelineEntriesRequest;
};
export type LoadSubagentTimelineRequest = {
  childId: string;
  sessionDbPath: string;
  page?: number | null;
  pageSize?: number | null;
};
export type LoadSubagentTimelineParameters = {
  request: LoadSubagentTimelineRequest;
};
export type LoadToolCallParameters = {
  sessionId: string;
  toolCallDbId: number;
  toolCallId?: string | null;
  toolPartIndex?: number;
};
export type NormalizeConfigPathRequest = { path: string };
export type NormalizeConfigPathParameters = {
  request: NormalizeConfigPathRequest;
};

export type RenameSessionRequest = { sessionId: string; name: string };
export type RenameSessionParameters = { request: RenameSessionRequest };
export type FrontendErrorReport = {
  kind: string;
  message: string;
  stack?: string | null;
  componentStack?: string | null;
  windowLabel: string;
  url: string;
  userAgent: string;
  timestamp: string;
};
export type ReportFrontendErrorParameters = { report: FrontendErrorReport };
export type ResumeSessionParameters = { request: SessionActionRequest };
export type SaveConfigSettingsParameters = {
  request: SaveConfigSettingsRequest;
};
export type SaveCoreConfigParameters = { request: SaveCoreConfigRequest };
export type SaveDesktopSettingsParameters = {
  request: SaveDesktopSettingsRequest;
};
export type SaveMcpServerParameters = { request: SaveMcpServerRequest };
export type SaveModelParameters = { request: SaveModelRequest };
export type SaveProviderParameters = { request: SaveProviderRequest };
export type SaveRuleRequest = { id: number; rule: string };
export type SaveRuleParameters = { request: SaveRuleRequest };
export type SaveSessionModelSettingsRequest = {
  expectedRevision: number;
  sessionId: string;
  modelId: string;
  modelAdditionalParams: unknown;
};
export type SaveSessionModelSettingsParameters = {
  request: SaveSessionModelSettingsRequest;
};
export type SaveSessionResourceRuleRequest = {
  sessionId: string;
  resourceKind: string;
  targetId: string;
  effect: string;
};
export type SaveSessionResourceRuleParameters = {
  request: SaveSessionResourceRuleRequest;
};
export type SendUserInputRequest = {
  commandKey: string;
  draftId: string;
  expectedConfigurationRevision: number | null;
  document: import("./inputDocument").UserDocument;
  target:
    | { kind: "existing"; sessionId: string; runId: string | null }
    | {
        kind: "new";
        binding: {
          project: SendSessionContext["project"] | null;
          workspaceDir: string | null;
        };
        execution: import("./inputDocument").ExecutionSettings;
      };
};
export type SendUserInputParameters = { request: SendUserInputRequest };
export type SetDefaultModelRequest = { id: string };
export type SetDefaultModelParameters = { request: SetDefaultModelRequest };
export type SetMcpServerEnabledRequest = { id: string; enabled: boolean };
export type SetMcpServerEnabledParameters = {
  request: SetMcpServerEnabledRequest;
};
export type StopSessionParameters = { request: SessionActionRequest };
export type TestMcpServerParameters = { request: SaveMcpServerRequest };
export type TruncateConversationRequest = {
  expectedHistoryRevision?: number;
  commandKey?: string;
  sessionId: string;
  startId: number;
};
export type TruncateConversationParameters = {
  request: TruncateConversationRequest;
};
export type AckMainWindowHealthParameters = { nonce: string; healthy: boolean };
export type BeginSessionWindowDragParameters = { sessionId: string };
export type FocusSessionWindowParameters = { sessionId: string };
export type OpenSessionWindowParameters = { sessionId: string };
export type SaveSidecarWindowStateRequest = {
  state: PersistedSidecarWindowState;
};
export type SaveSidecarWindowStateParameters = {
  request: SaveSidecarWindowStateRequest;
};
export type PopupBubbleMenuParameters = { x: number; y: number };
export type OpenSessionWorkspaceRequest = {
  sessionId: string;
  openerId: string;
};
export type OpenSessionWorkspaceWithParameters = {
  request: OpenSessionWorkspaceRequest;
};
