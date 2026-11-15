export type ApiEvent<T> = { payload: T; authoritative?: boolean };
export type Unsubscribe = () => void;
export interface SidecarTransport {
  resourceUrl?(path: string): string;
  request<T>(
    operation: string,
    parameters?: Record<string, unknown>,
  ): Promise<T>;
  subscribe<T>(
    topic: string,
    handler: (event: ApiEvent<T>) => void,
  ): Promise<Unsubscribe>;
}
let transport: SidecarTransport | undefined;
export function configureApi(adapter: SidecarTransport) {
  transport = adapter;
}
function currentTransport() {
  if (!transport) throw new Error("Sidecar API has not been configured");
  return transport;
}
export function apiRequest<T>(
  operation: string,
  parameters?: Record<string, unknown>,
): Promise<T> {
  return currentTransport().request<T>(operation, parameters);
}
export function subscribe<T>(
  topic: string,
  handler: (event: ApiEvent<T>) => void,
): Promise<Unsubscribe> {
  return currentTransport().subscribe(topic, handler);
}

export function apiResourceUrl(path: string): string {
  return path.startsWith("/api/")
    ? (currentTransport().resourceUrl?.(path) ?? path)
    : path;
}
