import React from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { SidecarApp } from "./app/SidecarApp";
import { readStoredAppTheme } from "./app/theme";
import "./styles.css";

const isSessionDragPreview = getCurrentWindow().label === "session-drag-preview";
const savedTheme = readStoredAppTheme(window.localStorage);
const sessionDragPreviewTone =
  savedTheme === "dark" || savedTheme === "glass" ? "dark" : "light";

createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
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
  </React.StrictMode>,
);
