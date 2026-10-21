import { api } from "../api/operations";

const LAST_FRONTEND_ERROR_KEY = "dolores-sidecar-last-frontend-error";

export const MAIN_WINDOW_HEALTH_PROBE_EVENT =
  "dolores:main-window-health-probe";
export const APP_READY_SELECTOR = '[data-dolores-app-ready="true"]';

export type FrontendErrorKind =
  "svelte-render" | "window-error" | "unhandled-rejection";

type FrontendErrorReport = {
  kind: FrontendErrorKind;
  message: string;
  stack?: string;
  componentStack?: string;
  windowLabel: string;
  url: string;
  userAgent: string;
  timestamp: string;
};

function errorDetails(value: unknown): { message: string; stack?: string } {
  if (value instanceof Error) {
    return { message: value.message || value.name, stack: value.stack };
  }
  if (typeof value === "string") {
    return { message: value };
  }
  try {
    return { message: JSON.stringify(value) };
  } catch {
    return { message: String(value) };
  }
}

export function reportFrontendError(
  kind: FrontendErrorKind,
  value: unknown,
  windowLabel: string,
  componentStack?: string,
) {
  const details = errorDetails(value);
  const report: FrontendErrorReport = {
    kind,
    message: details.message,
    stack: details.stack,
    componentStack,
    windowLabel,
    url: window.location.href,
    userAgent: window.navigator.userAgent,
    timestamp: new Date().toISOString(),
  };

  try {
    window.localStorage.setItem(
      LAST_FRONTEND_ERROR_KEY,
      JSON.stringify(report),
    );
  } catch {
    // Native logging remains available when storage is unavailable.
  }
  void api.reportFrontendError({ report }).catch((error) => {
    console.error("Failed to persist frontend error report", error, report);
  });
}

export function installGlobalFrontendDiagnostics(windowLabel: string) {
  window.addEventListener("error", (event) => {
    const location = event.filename
      ? `${event.filename}:${event.lineno}:${event.colno}`
      : undefined;
    const error =
      event.error ??
      new Error(location ? `${event.message} (${location})` : event.message);
    reportFrontendError("window-error", error, windowLabel);
  });

  window.addEventListener("unhandledrejection", (event) => {
    reportFrontendError("unhandled-rejection", event.reason, windowLabel);
  });
}
