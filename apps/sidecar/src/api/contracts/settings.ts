import type { SessionResourceRule } from "./sessions";
import type { SessionResourceItem } from "./sessions";

export type SettingsTab =
  "desktop" | "agents" | "models" | "mcp" | "installations" | "rules";

export type SessionModelSettings = {
 revision:number;
  modelId?: string | null;
  modelAdditionalParams: Record<string, unknown>;
};

export type SettingsOverview = {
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

export type SessionResourceSettings = {
  mcpRules: SessionResourceRule[];
  mcpServers: SessionResourceItem[];
};

export type WorkspaceOpenerKind = "fileManager" | "command";

export type WorkspaceOpenerSettings = {
  id: string;
  label: string;
  kind: WorkspaceOpenerKind;
  command: string;
  args: string[];
  icon: string;
  enabled: boolean;
};

export type WorkspaceOpenersSettings = {
  defaultId: string;
  items: WorkspaceOpenerSettings[];
};

export type WorkspaceIconCatalogEntry = {
  value: string;
  label: string;
  dataUrl: string;
};

export type SaveDesktopSettingsRequest = {
  dataHome: string;
  globalStopHotkey: string;
  logDirectory: string;
  sessionPageSize: number;
  workspaceOpeners: WorkspaceOpenersSettings;
};

export type CoreConfigSettings = {
  mainModelId: string;
  recoveryModelId: string;
};

export type SaveCoreConfigRequest = CoreConfigSettings;

export type RuleSettings = {
  id: number;
  rule: string;
};

export type ConfigSettings = {
  agentModelId: string;
  agentRules: string[];
  toolsManifests: string[];
  commandTimeoutMaxMs: string;
};

export type SaveConfigSettingsRequest = ConfigSettings;

export type ProviderSettings = {
  id: string;
  name: string;
  iconDataUrl: string | null;
  baseUrl: string;
  key: string;
  hasKey: boolean;
  apiProtocol: ApiProtocol;
};

export type ApiProtocol =
  "open_ai_responses" | "open_ai_chat_completions" | "anthropic_messages";

export type SearchMode = "local" | "native" | "auto";

export type ModelSettings = {
  webSearch?: SearchMode;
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

export type SaveProviderRequest = {
  id?: string;
  name: string;
  iconDataUrl?: string | null;
  baseUrl: string;
  key: string;
  apiProtocol: ApiProtocol;
  models?: SaveModelRequest[];
};

export type SaveModelRequest = {
  webSearch?: SearchMode;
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

export type McpServerSettings = {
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
  credentialRef?: string | null;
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

export type SaveMcpServerRequest = {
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
  credentialRef?: string | null;
  timeoutMs: string;
  connectTimeoutMs: string;
  toolsInclude: string;
  toolsExclude: string;
  allowedAgentKinds: string[];
  commandToolsJson: string;
};

export type TestMcpServerTool = {
  name: string;
};

export type McpServerTestState = {
  status: "testing" | "success" | "error";
  toolNames: string[];
  error: string | null;
};

export type ProviderTemplate = {
  id: string;
  name: string;
  iconDataUrl: string | null;
  baseUrls: ProviderBaseUrlTemplate[];
  apiProtocol: ApiProtocol;
  models: ModelTemplate[];
};

export type ProviderBaseUrlTemplate = {
  id: string;
  label: string;
  baseUrl: string;
};

export type ModelTemplate = {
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

export type ModelManagementDialog =
  | { kind: "new-provider" }
  | { kind: "edit-provider"; providerId: string }
  | { kind: "delete-provider"; providerId: string }
  | { kind: "new-model"; providerId: string }
  | { kind: "edit-model"; modelId: string }
  | { kind: "delete-model"; modelId: string };

export type AdditionalParamComponentName =
  "segmented" | "select" | "switch" | "slider" | "number" | "text";

export type AdditionalParamControlProps = {
  schema: Record<string, unknown>;
  ui: Record<string, unknown>;
  value: unknown;
  onChange: (value: unknown | undefined) => void;
};

export type AdditionalParamField = {
  component: AdditionalParamComponentName;
  description?: string;
  label: string;
  path: string[];
  schema: Record<string, unknown>;
  ui: Record<string, unknown>;
};
