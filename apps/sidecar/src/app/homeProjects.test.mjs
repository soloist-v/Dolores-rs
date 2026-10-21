import assert from "node:assert/strict";
import test from "node:test";
import {
  PROJECT_COLLAPSE_STORAGE_KEY,
  appendUniqueById,
  createHomeSessionRefresh,
  projectContextFromProject,
  projectContextFromSession,
  projectContextWithWorkspace,
  projectIsCollapsed,
  readProjectCollapseOverrides,
  reconcileProjectSessionPages,
  sortHomeProjects,
  shouldRefreshHomeSessions,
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

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

function refreshHarness() {
  const state = {
    query: "",
    overrides: {},
    pages: {},
    sessions: [],
    projects: [],
    rows: [{ id: "default", name: "Default", isDefault: true }, { id: "p", name: "Project", isDefault: false }],
    data: [{ id: "old", projectId: "p" }],
    loading: false,
    error: null,
    requests: [],
    listOverride: null,
  };
  const controller = createHomeSessionRefresh({
    recentLimit: 20,
    getQuery: () => state.query,
    getPageSize: () => 10,
    getCollapseOverrides: () => state.overrides,
    getPages: () => state.pages,
    setPages: (update) => { state.pages = update(state.pages); },
    setSessions: (items) => { state.sessions = items; },
    setProjects: (items) => { state.projects = items; },
    setLoading: (loading) => { state.loading = loading; },
    setError: (error) => { state.error = error; },
    errorMessage: String,
    listProjects: async () => state.rows,
    listSessions: async (request) => {
      state.requests.push(request);
      const override = state.listOverride?.(request);
      if (override) return override;
      const items = state.data.filter((item) => !request.projectId || item.projectId === request.projectId);
      return { items: items.slice(request.offset, request.offset + request.limit), hasMore: items.length > request.offset + request.limit };
    },
  });
  return { state, controller };
}

test("session notifications recognize the backend snake_case list category", () => {
  for (const kind of ["session", "session_list", "sessionList"]) {
    assert.equal(shouldRefreshHomeSessions(kind), true);
  }
  assert.equal(shouldRefreshHomeSessions("stream_chunk"), false);
  assert.equal(shouldRefreshHomeSessions("timeline"), false);
});

test("a listener registered before a project expands refreshes new sessions in both lists", async () => {
  const { state, controller } = refreshHarness();
  const notify = () => controller.refresh();
  state.overrides = { p: false };
  await controller.loadMore("p", true);
  state.data.unshift({ id: "new", projectId: "p" });

  await notify();

  assert.deepEqual(state.sessions.map((item) => item.id), ["new", "old"]);
  assert.deepEqual(state.pages.p.items.map((item) => item.id), ["new", "old"]);
  assert.equal(state.pages.p.loading, false);
});

test("a notification invalidates a cached collapsed project so reopening loads new sessions", async () => {
  const { state, controller } = refreshHarness();
  await controller.loadMore("p", true);
  state.data.unshift({ id: "new", projectId: "p" });
  state.requests = [];

  await controller.refresh();

  assert.equal(state.pages.p.loaded, false);
  assert(!state.requests.some((request) => request.projectId === "p"));
  state.overrides = { p: false };
  await controller.loadMore("p", true);
  assert.deepEqual(state.pages.p.items.map((item) => item.id), ["new", "old"]);
});

test("a later notification wins over an older project refresh", async () => {
  const { state, controller } = refreshHarness();
  state.overrides = { p: false };
  const pending = deferred();
  const started = deferred();
  state.listOverride = (request) => {
    if (request.projectId === "p") { started.resolve(); return pending.promise; }
  };
  const older = controller.refresh();
  await started.promise;
  state.listOverride = null;
  state.data.unshift({ id: "new", projectId: "p" });

  await controller.refresh();
  pending.resolve({ items: [{ id: "old", projectId: "p" }], hasMore: false });
  await older;

  assert.deepEqual(state.pages.p.items.map((item) => item.id), ["new", "old"]);
  assert.equal(state.loading, false);
  assert.equal(state.pages.p.loading, false);
});

test("an in-flight lazy page cannot append stale rows after a notification refresh", async () => {
  const { state, controller } = refreshHarness();
  state.overrides = { p: false };
  await controller.refresh();
  state.pages.p.hasMore = true;
  const pending = deferred();
  state.listOverride = (request) => request.offset > 0 ? pending.promise : null;
  const older = controller.loadMore("p");
  state.data = [{ id: "new", projectId: "p" }];

  await controller.refresh();
  pending.resolve({ items: [{ id: "deleted", projectId: "p" }], hasMore: false });
  await older;

  assert.deepEqual(state.pages.p.items.map((item) => item.id), ["new"]);
});

test("search invalidation rejects old results and releases project loading guards", async () => {
  const { state, controller } = refreshHarness();
  state.overrides = { p: false };
  const pending = deferred();
  state.listOverride = () => pending.promise;
  const older = controller.loadMore("p", true);
  state.query = "new query";
  controller.invalidate();
  assert.equal(state.pages.p.loading, false);
  state.listOverride = null;
  state.data = [{ id: "matching", projectId: "p" }];

  await controller.refresh();
  pending.resolve({ items: [{ id: "stale", projectId: "p" }], hasMore: false });
  await older;

  assert.equal(state.pages.p.query, "new query");
  assert.deepEqual(state.pages.p.items.map((item) => item.id), ["matching"]);
});

test("project loading failures can be retried after reopening", async () => {
  const { state, controller } = refreshHarness();
  state.listOverride = () => Promise.reject(new Error("offline"));
  await controller.loadMore("p", true);
  assert.equal(state.pages.p.loading, false);
  assert.equal(state.pages.p.loaded, false);
  assert.match(state.pages.p.error, /offline/);

  state.listOverride = null;
  await controller.loadMore("p", true);
  assert.equal(state.pages.p.loaded, true);
  assert.equal(state.pages.p.error, undefined);
});

test("refresh uses the current loaded page size and reloads invalidated pages from the beginning", async () => {
  const { state, controller } = refreshHarness();
  state.overrides = { p: false };
  state.data = Array.from({ length: 40 }, (_, i) => ({ id: String(i), projectId: "p" }));
  await controller.loadMore("p");
  await controller.loadMore("p");
  await controller.loadMore("p");
  state.data.unshift({ id: "new", projectId: "p" });

  await controller.refresh();

  assert.equal(state.pages.p.items.length, 30);
  assert.equal(state.pages.p.items[0].id, "new");
  assert.equal(state.requests.at(-1).limit, 30);

  controller.invalidate();
  await controller.loadMore("p");
  assert.equal(state.requests.at(-1).offset, 0);
  assert.equal(state.pages.p.items[0].id, "new");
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
