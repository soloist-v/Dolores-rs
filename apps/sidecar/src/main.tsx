import React from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { invoke } from "@tauri-apps/api/core";
import { AppErrorBoundary } from "./app/AppErrorBoundary";
import { SidecarApp } from "./app/SidecarApp";
import {
  APP_READY_SELECTOR,
  installGlobalFrontendDiagnostics,
  MAIN_WINDOW_HEALTH_PROBE_EVENT,
} from "./app/frontendDiagnostics";
import { readStoredAppTheme } from "./app/theme";
import "./styles.css";

const currentWindow = getCurrentWindow();
const windowLabel = currentWindow.label;
const isSessionDragPreview = windowLabel === "session-drag-preview";
const savedTheme = readStoredAppTheme(window.localStorage);
const sessionDragPreviewTone =
  savedTheme === "dark" || savedTheme === "glass" ? "dark" : "light";

installGlobalFrontendDiagnostics(windowLabel);
if (windowLabel === "main") {
  window.addEventListener(MAIN_WINDOW_HEALTH_PROBE_EVENT, (event) => {
    const nonce = (event as CustomEvent<unknown>).detail;
    if (typeof nonce !== "string" || !nonce) {
      return;
    }
    void invoke("ack_main_window_health", {
      nonce,
      healthy: document.querySelector(APP_READY_SELECTOR) !== null,
    }).catch((error) => console.warn("Failed to acknowledge main window health probe", error));
  });
}

createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <AppErrorBoundary windowLabel={windowLabel}>
      {isSessionDragPreview ? (
        <div
          className="session-drag-preview"
          data-session-drag-preview="true"
          data-preview-tone={sessionDragPreviewTone}
          aria-hidden="true"
        >
          <div className="session-drag-preview-surface" />
        </div>
      ) : (
        <SidecarApp />
      )}
    </AppErrorBoundary>
  </React.StrictMode>,
);
