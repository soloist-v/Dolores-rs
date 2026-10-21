export type NodeEnvironment = {
  id: string;
  name: string;
  path: string;
  resolvedPath: string;
  source: "existing" | "installed";
  version: string;
  npxVersion: string;
  available: boolean;
  error: string | null;
};

export type NodeEnvironmentsOverview = {
  defaultId: string | null;
  items: NodeEnvironment[];
  defaultInstallDirectory: string;
};

export type SaveNodeEnvironmentRequest = {
  id?: string;
  name: string;
  path: string;
};

export type InstallNodeEnvironmentRequest = {
  requestId: number;
  name: string;
  targetDirectory: string;
};
