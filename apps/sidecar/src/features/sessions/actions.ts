import { isDesktop } from "../../platform/desktop";
import { desktopApi } from "../../platform/operations";
import type { SidecarActions } from "../../state/actionContracts";
import type {
  SessionSummary,
  ProjectSummary,
  ProjectSessionState,
} from "../../api/contracts/sessions";

import type { AddProjectDraft } from "../../api/contracts/composer";
import { errorMessage } from "../../lib/format";
import { isSessionWindow } from "../../platform/windows";
import {
  projectIsCollapsed,
  projectContextWithWorkspace,
} from "../../app/homeProjects";

import {
  failTimelineOpen,
  completeTimelineOpen,
} from "../../app/timelineWindowState";

import { api } from "../../api/operations";
import type { SidecarController } from "../../state/controller";
export function createSessionActions(
  app: SidecarController,
): Pick<
  SidecarActions,
  | "commitProjectSessionPages"
  | "refreshSessions"
  | "loadMoreProjectSessions"
  | "toggleProjectGroup"
  | "confirmHomeProjectWorkspace"
  | "beginAddProject"
  | "saveNewProject"
  | "restoreSessionPageSize"
  | "refreshActiveSessionSummary"
  | "openSession"
  | "deleteSession"
  | "renameSession"
> {
  function commitProjectSessionPages(
    update: (
      current: Record<string, ProjectSessionState>,
    ) => Record<string, ProjectSessionState>,
  ) {
    const next = update(app.projectSessionsRef.current);
    app.projectSessionsRef.current = next;
    app.setProjectSessions(next);
  }

  function refreshSessions(): Promise<void> {
    return app.homeSessionRefresh.refresh();
  }

  function loadMoreProjectSessions(
    projectId: string,
    reset = false,
  ): Promise<void> {
    return app.homeSessionRefresh.loadMore(projectId, reset);
  }

  function toggleProjectGroup(project: ProjectSummary) {
    const collapsed = projectIsCollapsed(
      project,
      app.projectCollapseOverridesRef.current,
    );
    const overrides = {
      ...app.projectCollapseOverridesRef.current,
      [project.id]: !collapsed,
    };
    app.projectCollapseOverridesRef.current = overrides;
    app.setProjectCollapseOverrides(overrides);
    const page = app.projectSessionsRef.current[project.id];
    if (
      collapsed &&
      (!page?.loaded || page.query !== app.sessionQueryRef.current.trim())
    ) {
      void app.loadMoreProjectSessions(project.id, true);
    }
  }

  function confirmHomeProjectWorkspace(
    project: ProjectSummary,
    workspace: string,
  ) {
    const normalizedWorkspace = workspace.trim();
    app.setProjectContext(
      projectContextWithWorkspace(project, normalizedWorkspace),
    );
    app.setNewSessionWorkspace(normalizedWorkspace || null);
    app.setProjectWorkspaceCandidate(null);
    window.requestAnimationFrame(() =>
      app.composerTextareaRef.current?.focus(),
    );
  }

  function beginAddProject() {
    app.setAddProjectDraft({ name: "", path: "" });
  }

  async function saveNewProject(draft: AddProjectDraft) {
    app.setCreatingProject(true);
    app.setError(null);
    try {
      await api.createProject({
        request: { name: draft.name.trim(), rootPath: draft.path.trim() },
      });
      app.setAddProjectDraft(null);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setCreatingProject(false);
    }
  }

  async function restoreSessionPageSize() {
    try {
      const pageSize = await api.loadSessionPageSize();
      app.sessionPageSizeRef.current = pageSize;
      app.setSessionPageSize(pageSize);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSessionPageSizeLoaded(true);
    }
  }

  async function refreshActiveSessionSummary(
    sessionId: string,
    silent: boolean,
  ) {
    try {
      const session = await api.loadSessionSummary({
        sessionId,
      });
      app.setView((current) =>
        current.name === "chat" && current.session.id === sessionId
          ? { name: "chat", session }
          : current,
      );
    } catch (caught) {
      if (!silent) {
        app.setError(errorMessage(caught));
      }
    }
  }

  async function openSession(session: SessionSummary) {
    if (isDesktop && !isSessionWindow) {
      try {
        const focused = await desktopApi.focusSessionWindow({
          sessionId: session.id,
        });
        if (focused) {
          return;
        }
      } catch (caught) {
        console.warn("Failed to check for a dedicated session window", caught);
      }
    }
    app.setView({ name: "chat", session });
    const timelineToken = app.beginTimelineSession(session.id);
    app.resetStreamPreview();
    app.setError(null);
    await app.refreshStreamPreview(session.id, true);
    if (app.ownsTimelineRequest(timelineToken)) {
      await app.refreshChatSession(session.id, false);
    }
  }

  async function deleteSession(
    session: SessionSummary,
    removeWorkspace: boolean,
  ) {
    app.setSessionMenu(null);
    app.setDeleteSessionCandidate(null);
    app.setDeleteWorkspace(false);
    app.setLoadingSessions(true);
    app.setError(null);
    try {
      const result = await api.deleteSession({
        request: { sessionId: session.id, deleteWorkspace: removeWorkspace },
      });
      if (app.view.name === "chat" && app.view.session.id === session.id) {
        app.setView({ name: "sessions" });
        app.clearTimelineSession();
      }
      if (result.cleanupErrors.length > 0) {
        app.setError(result.cleanupErrors.join("\n"));
      }
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setLoadingSessions(false);
    }
  }

  async function renameSession(session: SessionSummary, title: string) {
    const nextTitle = title.trim();
    if (!nextTitle) {
      app.setError("Session title is required.");
      return;
    }
    app.setSessionMenu(null);
    app.setRenameSessionCandidate(null);
    app.setRenameSessionTitle("");
    app.setLoadingSessions(true);
    app.setError(null);
    try {
      await api.renameSession({
        request: { sessionId: session.id, name: nextTitle },
      });
      if (app.view.name === "chat" && app.view.session.id === session.id) {
        app.setView({
          name: "chat",
          session: { ...app.view.session, title: nextTitle },
        });
      }
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setLoadingSessions(false);
    }
  }
  return {
    commitProjectSessionPages,
    refreshSessions,
    loadMoreProjectSessions,
    toggleProjectGroup,
    confirmHomeProjectWorkspace,
    beginAddProject,
    saveNewProject,
    restoreSessionPageSize,
    refreshActiveSessionSummary,
    openSession,
    deleteSession,
    renameSession,
  };
}
