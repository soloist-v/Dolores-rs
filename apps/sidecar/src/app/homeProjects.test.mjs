import assert from "node:assert/strict";
import test from "node:test";
import {
  PROJECT_COLLAPSE_STORAGE_KEY,
  appendUniqueById,
  projectContextFromProject,
  projectContextFromSession,
  projectContextWithWorkspace,
  projectIsCollapsed,
  readProjectCollapseOverrides,
  reconcileProjectSessionPages,
  sortHomeProjects,
} from "./homeProjects.ts";

test("selecting Default creates an explicit project context", () => {
  assert.deepEqual(
    projectContextFromProject({
      id: "default",
      name: "Default",
      rootPath: null,
    }),
    {
      kind: "existing",
      projectId: "default",
      label: "Default",
      path: undefined,
    },
  );
});

test("selecting a grouped session keeps its project and uses its workspace", () => {
  assert.deepEqual(
    projectContextFromSession(
      { id: "project-1", name: "Project 1", rootPath: "C:\\project" },
      { workspace: "C:\\project\\packages\\app" },
    ),
    {
      kind: "existing",
      projectId: "project-1",
      label: "Project 1",
      path: "C:\\project\\packages\\app",
    },
  );
});

test("a project context can override its root with a session workspace", () => {
  assert.deepEqual(
    projectContextWithWorkspace(
      { id: "project-1", name: "Project 1", rootPath: "C:\\project" },
      "C:\\other-directory",
    ),
    {
      kind: "existing",
      projectId: "project-1",
      label: "Project 1",
      path: "C:\\other-directory",
    },
  );
});

test("collapse overrides are validated and preserve explicit expanded state", () => {
  const storage = {
    getItem(key) {
      assert.equal(key, PROJECT_COLLAPSE_STORAGE_KEY);
      return JSON.stringify({ default: true, alpha: false, ignored: "no" });
    },
  };
  const overrides = readProjectCollapseOverrides(storage);
  assert.deepEqual(overrides, { default: true, alpha: false });
  assert.equal(projectIsCollapsed({ id: "default", isDefault: true }, overrides), true);
  assert.equal(projectIsCollapsed({ id: "alpha", isDefault: false }, overrides), false);
  assert.equal(projectIsCollapsed({ id: "new", isDefault: false }, overrides), true);
});

test("projects are ordered default first and then by latest session activity", () => {
  const projects = sortHomeProjects([
    { id: "quiet", name: "Quiet", isDefault: false, latestSessionUpdatedAt: null },
    { id: "older", name: "Older", isDefault: false, latestSessionUpdatedAt: "2026-01-01" },
    { id: "default", name: "Default", isDefault: true, latestSessionUpdatedAt: null },
    { id: "newer", name: "Newer", isDefault: false, latestSessionUpdatedAt: "2026-07-27" },
  ]);
  assert.deepEqual(projects.map((project) => project.id), ["default", "newer", "older", "quiet"]);
});

test("lazy pages append without duplicating sessions", () => {
  assert.deepEqual(
    appendUniqueById([{ id: "a" }, { id: "b" }], [{ id: "b" }, { id: "c" }]),
    [{ id: "a" }, { id: "b" }, { id: "c" }],
  );
});

test("recent session summaries refresh matching project session cache entries", () => {
  const staleSession = { id: "session-1", agentLiveStatus: "dead", status: "ready" };
  const unrelatedSession = { id: "session-2", agentLiveStatus: "dead", status: "completed" };
  const liveSession = { id: "session-1", agentLiveStatus: "alive", status: "running" };
  const pages = {
    "project-1": {
      items: [staleSession, unrelatedSession],
      hasMore: false,
    },
  };

  const reconciled = reconcileProjectSessionPages(pages, [liveSession]);

  assert.notEqual(reconciled, pages);
  assert.equal(reconciled["project-1"].items[0], liveSession);
  assert.equal(reconciled["project-1"].items[1], unrelatedSession);
  assert.equal(pages["project-1"].items[0], staleSession);
});

test("project session reconciliation preserves state when no cached session matches", () => {
  const pages = {
    "project-1": {
      items: [{ id: "session-1", agentLiveStatus: "dead" }],
      hasMore: false,
    },
  };

  assert.equal(
    reconcileProjectSessionPages(pages, [{ id: "session-2", agentLiveStatus: "alive" }]),
    pages,
  );
});
