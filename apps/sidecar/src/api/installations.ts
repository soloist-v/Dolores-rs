import { apiRequest } from "./client";
import type {
  InstallationOverview,
  InstallerPackage,
  InstallPlan,
  InstallJob,
  InstalledResource,
  RuntimeKind,
} from "./contracts/installations";

function fileData(file: File): Promise<string> {
  if (file.size > 128 * 1024 * 1024)
    return Promise.reject(new Error("Installer archive exceeds 128 MiB"));
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () =>
      reject(reader.error ?? new Error("Unable to read installer package"));
    reader.onload = () => resolve(String(reader.result).split(",", 2)[1] ?? "");
    reader.readAsDataURL(file);
  });
}
export const installationsApi = {
  overview: () => apiRequest<InstallationOverview>("installation_overview"),
  import: async (file: File) =>
    apiRequest<InstallerPackage>("import_installer", {
      request: { filename: file.name, data: await fileData(file) },
    }),
  removeInstaller: (digest: string) =>
    apiRequest<void>("delete_installer", { request: { digest } }),
  plan: (digest: string, inputs: Record<string, string>) =>
    apiRequest<InstallPlan>("plan_installation", {
      request: { digest, inputs },
    }),
  start: (planId: string) =>
    apiRequest<InstallJob>("start_installation", { request: { planId } }),
  job: (id: string) =>
    apiRequest<InstallJob>("get_install_job", { request: { id } }),
  verify: (id: string) =>
    apiRequest<InstallJob>("verify_installation", { request: { id } }),
  cancel: (id: string) =>
    apiRequest<void>("cancel_installation", { request: { id } }),
  abandon: (id: string) =>
    apiRequest<void>("abandon_installation", { request: { id } }),
  adopt: (runtime: RuntimeKind, name: string, path: string) =>
    apiRequest<InstalledResource>("adopt_environment", {
      request: { runtime, name, path },
    }),
  setDefault: (runtime: RuntimeKind, id: string) =>
    apiRequest<void>("set_default_environment", { request: { runtime, id } }),
  removeResource: (id: string) =>
    apiRequest<void>("delete_installed_resource", { request: { id } }),
  renameResource: (id: string, name: string) =>
    apiRequest<void>("rename_installed_resource", { request: { id, name } }),
};
