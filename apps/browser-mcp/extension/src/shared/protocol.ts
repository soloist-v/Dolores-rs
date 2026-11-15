export type BrowserKind = "chrome" | "edge" | "firefox";
export interface Operation { action: string; [key: string]: any }
export interface Invocation { id: string; target?: { tabId: string; frameId?: string }; operation: Operation; timeoutMs: number; files?: { name: string; data: string }[] }
export interface ControlError { code: string; message: string }
export function failure(code: string, message: string): never { throw Object.assign(new Error(message), { code }); }
export function errorData(error: unknown): ControlError {
  const value = error as Partial<ControlError>;
  return { code: value?.code || "browser_error", message: String(value?.message || error) };
}
export function unpack(text: string): any { const value = JSON.parse(text); if (!value.ok) failure(value.error.code, value.error.message); return value.value; }
export const PROTOCOL = 1;
export const NATIVE_HOST = "com.dolores.browser_mcp";
