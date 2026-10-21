import { desktopApi } from "./operations";
import type { SidecarActions } from "../state/actionContracts";
import type { SessionSummary } from "../api/contracts/sessions";
import { errorMessage } from "../lib/format";
import type { SidecarController } from "../state/controller";
import { isDesktop } from "./desktop";
import {
  isBubbleWindow,
  appWindow,
  captureWindowBounds,
  captureWindowPosition,
} from "./windows";
import type { PersistedSidecarWindowState, WindowPoint } from "./contracts";
import { Window } from "@tauri-apps/api/window";
export function createDesktopActions(
  app: SidecarController,
): Pick<
  SidecarActions,
  | "finishSessionDetach"
  | "restoreSidecarWindowState"
  | "setupSidecarWindowStatePersistence"
  | "scheduleSidecarWindowStateSave"
  | "saveSidecarWindowState"
  | "openSessionInNewWindow"
  | "dragSessionInNewWindow"
  | "openSessionWorkspaceWith"
  | "enterBubbleMode"
  | "exitBubbleMode"
> {
  function finishSessionDetach(session: SessionSummary) {
    const currentView = app.viewRef.current;
    if (currentView.name === "chat" && currentView.session.id === session.id) {
      app.setView({ name: "sessions" });
      app.clearTimelineSession();
      app.resetStreamPreview();
    }
  }

  async function restoreSidecarWindowState() {
    if (!isDesktop) return;
    app.restoringWindowStateRef.current = true;
    try {
      const state = await desktopApi.restoreMainWindowState();
      app.sidecarWindowStateRef.current = state;
      app.setSidecarWindowState(state);
      if (state.mode === "bubble") {
        const restored = await desktopApi.enterBubbleMode();
        app.sidecarWindowStateRef.current = restored;
        app.setSidecarWindowState(restored);
      }
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      window.setTimeout(() => {
        app.restoringWindowStateRef.current = false;
      }, 300);
    }
  }

  async function setupSidecarWindowStatePersistence() {
    if (!isDesktop) return () => {};
    const unlistenMoved = await appWindow.onMoved(() => {
      app.scheduleSidecarWindowStateSave(isBubbleWindow ? "bubble" : "main");
    });
    const unlistenResized = isBubbleWindow
      ? null
      : await appWindow.onResized(() => {
          app.scheduleSidecarWindowStateSave("main");
        });
    return () => {
      unlistenMoved();
      unlistenResized?.();
      if (app.windowSaveTimerRef.current != null) {
        window.clearTimeout(app.windowSaveTimerRef.current);
        app.windowSaveTimerRef.current = null;
      }
    };
  }

  function scheduleSidecarWindowStateSave(mode: "main" | "bubble") {
    if (
      app.restoringWindowStateRef.current ||
      app.bubbleTransitionRef.current
    ) {
      return;
    }
    if (app.windowSaveTimerRef.current != null) {
      window.clearTimeout(app.windowSaveTimerRef.current);
    }
    app.windowSaveTimerRef.current = window.setTimeout(() => {
      app.windowSaveTimerRef.current = null;
      void app.saveSidecarWindowState(mode);
    }, 350);
  }

  async function saveSidecarWindowState(mode: "main" | "bubble") {
    if (!isDesktop) return;
    try {
      const state: PersistedSidecarWindowState = { mode };
      if (mode === "main") {
        const mainWindow = isBubbleWindow
          ? await Window.getByLabel("main")
          : appWindow;
        if (!mainWindow) {
          return;
        }
        const maximized = await mainWindow.isMaximized();
        state.mainMaximized = maximized;
        if (!maximized) {
          state.main = await captureWindowBounds(mainWindow);
        }
      } else {
        const bubbleWindow = isBubbleWindow
          ? appWindow
          : await Window.getByLabel("bubble");
        if (bubbleWindow) {
          state.bubblePosition = await captureWindowPosition(bubbleWindow);
        }
      }
      await desktopApi.saveSidecarWindowState({ request: { state } });
      if (state.bubblePosition) {
        const next = {
          ...app.sidecarWindowStateRef.current,
          bubblePosition: state.bubblePosition,
        };
        app.sidecarWindowStateRef.current = next;
        app.setSidecarWindowState(next);
      }
    } catch (caught) {
      console.warn("failed to save sidecar window state", caught);
    }
  }

  async function openSessionInNewWindow(session: SessionSummary) {
    if (!isDesktop) {
      await app.openSession(session);
      return;
    }
    app.setSessionMenu(null);
    app.setError(null);
    try {
      await desktopApi.openSessionWindow({ sessionId: session.id });
      app.finishSessionDetach(session);
    } catch (caught) {
      app.setError(errorMessage(caught));
    }
  }

  async function dragSessionInNewWindow(
    session: SessionSummary,
  ): Promise<boolean> {
    if (!isDesktop) return false;
    app.setSessionMenu(null);
    app.setError(null);
    try {
      const detached = await desktopApi.beginSessionWindowDrag({
        sessionId: session.id,
      });
      if (detached) {
        app.finishSessionDetach(session);
      }
      return detached;
    } catch (caught) {
      app.setError(errorMessage(caught));
      return false;
    }
  }

  async function openSessionWorkspaceWith(
    session: SessionSummary,
    openerId: string,
  ) {
    if (!isDesktop) return;
    app.setSessionMenu(null);
    app.setError(null);
    try {
      await desktopApi.openSessionWorkspaceWith({
        request: { sessionId: session.id, openerId },
      });
    } catch (caught) {
      app.setError(errorMessage(caught));
    }
  }

  async function enterBubbleMode(anchor?: WindowPoint) {
    if (isBubbleWindow || app.bubbleTransitionRef.current) {
      return;
    }
    app.bubbleTransitionRef.current = true;
    try {
      const restored = await desktopApi.enterBubbleMode(anchor);
      app.sidecarWindowStateRef.current = restored;
      app.setSidecarWindowState(restored);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.bubbleTransitionRef.current = false;
    }
  }

  async function exitBubbleMode() {
    if (app.bubbleTransitionRef.current) {
      return;
    }
    app.bubbleTransitionRef.current = true;
    try {
      if (isBubbleWindow) {
        await app.saveSidecarWindowState("bubble");
      }
      await desktopApi.showMainWindowRecovering();
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.bubbleTransitionRef.current = false;
    }
  }
  return {
    finishSessionDetach,
    restoreSidecarWindowState,
    setupSidecarWindowStatePersistence,
    scheduleSidecarWindowStateSave,
    saveSidecarWindowState,
    openSessionInNewWindow,
    dragSessionInNewWindow,
    openSessionWorkspaceWith,
    enterBubbleMode,
    exitBubbleMode,
  };
}
