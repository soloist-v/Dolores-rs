export type RuntimeKind = "node" | "python" | "uv" | "powershell" | "lua";
export type ResourceKind = "environment" | "browser_extension";
export type OutputDeclaration = {
  key: string;
  lifetime: "registered" | "forever";
} & (
  | { kind: "environment"; runtime: RuntimeKind; root: string }
  | {
      kind: "browser_extension";
      browser: string;
      profile: string;
      extensionId: string;
    }
);
export type InstallerInput = {
  label: string;
  kind: "string" | "directory" | "choice" | "string_list";
  default?: string | null;
  choices: string[];
};
export type InstallerPackage = {
  digest: string;
  builtin: boolean;
  manifest: {
    protocol: number;
    id: string;
    version: string;
    name: string;
    description: string;
    icon?: string | null;
    platforms: string[];
    inputs: Record<string, InstallerInput>;
    outputs: OutputDeclaration[];
    scripts: { install: string; verify: string };
    resources: string[];
    requires: string[];
  };
};
export type InstallPlan = {
  id: string;
  package: InstallerPackage;
  inputs: Record<string, string>;
  outputs: OutputDeclaration[];
  createdAt: number;
  expiresAt: number;
};
export type InstallState =
  | "queued"
  | "running"
  | "waiting_for_user"
  | "needs_attention"
  | "succeeded"
  | "cancelled"
  | "abandoned";
export type InstallJob = {
  id: string;
  plan: InstallPlan;
  state: InstallState;
  message: string;
  log: string;
  createdAt: number;
  updatedAt: number;
};
type ResourceBase = {
  id: string;
  jobId?: string | null;
  createdAt: number;
  key: string;
  name: string;
};
export type InstalledResource = ResourceBase &
  (
    | {
        kind: "environment";
        runtime: RuntimeKind;
        root: string;
        version: string;
        commands: Record<string, string>;
        env: Record<string, string>;
      }
    | {
        kind: "browser_extension";
        browser: string;
        profile: string;
        extensionId: string;
        version: string;
        installationMethod: string;
        location: string;
      }
  );
export type InstallationOverview = {
  bundledRuntimes?: {
    pythonVersion: string;
    nodeVersion: string;
    uvVersion: string;
  } | null;
  packages: InstallerPackage[];
  resources: InstalledResource[];
  defaults: Partial<Record<RuntimeKind, string>>;
  jobs: InstallJob[];
  platform: string;
  defaultInstallRoot: string;
  icons: Record<string, string>;
};
