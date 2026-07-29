export const PROJECT_COLLAPSE_STORAGE_KEY = "dolores-sidecar-project-collapse-v1";

export type ProjectCollapseOverrides = Record<string, boolean>;

export type HomeProject = {
  id: string;
  name: string;
  rootPath?: string | null;
  isDefault: boolean;
  latestSessionUpdatedAt?: string | null;
};

export type ExistingProjectContext = {
  kind: "existing";
  projectId: string;
  label: string;
  path?: string;
};

export function projectContextFromProject(
  project: Pick<HomeProject, "id" | "name" | "rootPath">,
): ExistingProjectContext {
  return {
    kind: "existing",
    projectId: project.id,
    label: project.name,
    path: project.rootPath ?? undefined,
  };
}

export function readProjectCollapseOverrides(
  storage: Pick<Storage, "getItem">,
): ProjectCollapseOverrides {
  try {
    const raw = storage.getItem(PROJECT_COLLAPSE_STORAGE_KEY);
    if (!raw) {
      return {};
    }
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return {};
    }
    return Object.fromEntries(
      Object.entries(parsed).filter((entry): entry is [string, boolean] =>
        typeof entry[1] === "boolean",
      ),
    );
  } catch {
    return {};
  }
}

export function projectIsCollapsed(
  project: Pick<HomeProject, "id" | "isDefault">,
  overrides: ProjectCollapseOverrides,
): boolean {
  return overrides[project.id] ?? !project.isDefault;
}

export function sortHomeProjects<T extends HomeProject>(projects: T[]): T[] {
  return [...projects].sort((left, right) => {
    if (left.isDefault !== right.isDefault) {
      return left.isDefault ? -1 : 1;
    }
    const activityOrder = (right.latestSessionUpdatedAt ?? "").localeCompare(
      left.latestSessionUpdatedAt ?? "",
    );
    if (activityOrder !== 0) {
      return activityOrder;
    }
    const nameOrder = left.name.localeCompare(right.name, undefined, { sensitivity: "base" });
    return nameOrder || left.id.localeCompare(right.id);
  });
}

export function appendUniqueById<T extends { id: string }>(current: T[], next: T[]): T[] {
  const ids = new Set(current.map((item) => item.id));
  return [...current, ...next.filter((item) => !ids.has(item.id) && ids.add(item.id))];
}
