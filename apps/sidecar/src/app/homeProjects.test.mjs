import assert from "node:assert/strict";
import test from "node:test";
import {
  PROJECT_COLLAPSE_STORAGE_KEY,
  appendUniqueById,
  projectContextFromProject,
  projectIsCollapsed,
  readProjectCollapseOverrides,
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
