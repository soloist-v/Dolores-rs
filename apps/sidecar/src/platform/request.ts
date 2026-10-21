import { invoke } from "@tauri-apps/api/core";
/** Native window/filesystem integration is independent of the business HTTP transport. */
export const desktopRequest = <T>(
  operation: string,
  parameters?: Record<string, unknown>,
): Promise<T> => invoke<T>(operation, parameters);
export interface ServerInfo {
  localUrl: string;
  addresses: string[];
  port: number;
}
export const getServerInfo = () =>
  desktopRequest<ServerInfo>("server_connection_info");
