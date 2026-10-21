import { desktopApi } from "./platform/operations";
import { mount } from "svelte";
import App from "./App.svelte";
import { configureApi } from "./api/client";
import { desktopRequest, getServerInfo } from "./platform/request";
import { createHttpTransport } from "./api/transports/http";
import { desktopWindow, isDesktop } from "./platform/desktop";
import {
  APP_READY_SELECTOR,
  installGlobalFrontendDiagnostics,
  MAIN_WINDOW_HEALTH_PROBE_EVENT,
} from "./app/frontendDiagnostics";
import "./styles.css";
if (desktopWindow.label === "main")
  window.addEventListener(MAIN_WINDOW_HEALTH_PROBE_EVENT, (event) => {
    const nonce = (event as CustomEvent<unknown>).detail;
    if (typeof nonce === "string" && nonce)
      void desktopApi
        .ackMainWindowHealth({
          nonce,
          healthy: document.querySelector(APP_READY_SELECTOR) !== null,
        })
        .catch(console.warn);
  });
if (desktopWindow.label === "bubble")
  window.addEventListener("dolores:bubble-window-health-probe", (event) => {
    const nonce = (event as CustomEvent<unknown>).detail;
    const button = document.querySelector<HTMLElement>(
      '[data-bubble="true"] button',
    );
    if (typeof nonce === "string" && nonce)
      void desktopApi
        .ackBubbleWindowHealth({
          nonce,
          healthy: Boolean(button && button.getBoundingClientRect().width > 0),
        })
        .catch(console.warn);
  });
let diagnosticsInstalled = false;
async function start() {
  const base = isDesktop
    ? (await getServerInfo()).localUrl
    : (import.meta.env.VITE_API_BASE_URL ?? location.origin);
  const http = createHttpTransport(base);
  const native = new Set(["report_frontend_error"]);
  configureApi(
    isDesktop
      ? {
          ...http,
          request: (operation, parameters) =>
            native.has(operation)
              ? desktopRequest(operation, parameters)
              : http.request(operation, parameters),
        }
      : http,
  );
  if (!diagnosticsInstalled) {
    installGlobalFrontendDiagnostics(desktopWindow.label);
    diagnosticsInstalled = true;
  }
  mount(App, { target: document.getElementById("root")! });
}
function showStartupError(error: unknown) {
  const root = document.getElementById("root")!;
  root.replaceChildren();
  const message = document.createElement("p");
  message.textContent = `Server failed to start: ${String(error)}`;
  const retry = document.createElement("button");
  retry.textContent = "Retry";
  retry.onclick = () => {
    retry.disabled = true;
    void start().catch(showStartupError);
  };
  root.append(message, retry);
}
void start().catch(showStartupError);
