import { apiRequest } from "./client";
import type {
  InstallNodeEnvironmentRequest,
  NodeEnvironmentsOverview,
  SaveNodeEnvironmentRequest,
} from "./contracts/node";

export const nodeEnvironmentsApi = {
  list: () => apiRequest<NodeEnvironmentsOverview>("list_node_environments"),
  save: (request: SaveNodeEnvironmentRequest) =>
    apiRequest<void>("save_node_environment", { request }),
  install: (request: InstallNodeEnvironmentRequest) =>
    apiRequest<void>("install_node_environment", { request }),
  setDefault: (id: string) =>
    apiRequest<void>("set_default_node_environment", { request: { id } }),
  remove: (id: string) =>
    apiRequest<void>("delete_node_environment", { request: { id } }),
};
