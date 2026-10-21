export const PROJECT_COLLAPSE_STORAGE_KEY =
  "dolores-sidecar-project-collapse-v1";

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

export function projectContextFromSession(
  project: Pick<HomeProject, "id" | "name" | "rootPath">,
  session: { workspace: string },
): ExistingProjectContext {
  return projectContextWithWorkspace(project, session.workspace);
}

export function projectContextWithWorkspace(
  project: Pick<HomeProject, "id" | "name" | "rootPath">,
  workspace: string,
): ExistingProjectContext {
  const context = projectContextFromProject(project);
  return {
    ...context,
    path: workspace.trim() || context.path,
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
      Object.entries(parsed).filter(
        (entry): entry is [string, boolean] => typeof entry[1] === "boolean",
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
    const nameOrder = left.name.localeCompare(right.name, undefined, {
      sensitivity: "base",
    });
    return nameOrder || left.id.localeCompare(right.id);
  });
}

export function appendUniqueById<T extends { id: string }>(
  current: T[],
  next: T[],
): T[] {
  const ids = new Set(current.map((item) => item.id));
  return [
    ...current,
    ...next.filter((item) => !ids.has(item.id) && ids.add(item.id)),
  ];
}

export function reconcileProjectSessionPages<
  T extends { id: string },
  P extends { items: T[] },
>(pages: Record<string, P>, sessions: readonly T[]): Record<string, P> {
  if (sessions.length === 0) {
    return pages;
  }
  const sessionsById = new Map(
    sessions.map((session) => [session.id, session]),
  );
  let next = pages;
  for (const [projectId, page] of Object.entries(pages)) {
    let items = page.items;
    for (let index = 0; index < page.items.length; index += 1) {
      const replacement = sessionsById.get(page.items[index].id);
      if (!replacement || replacement === page.items[index]) {
        continue;
      }
      if (items === page.items) {
        items = [...page.items];
      }
      items[index] = replacement;
    }
    if (items !== page.items) {
      if (next === pages) {
        next = { ...pages };
      }
      next[projectId] = { ...page, items };
    }
  }
  return next;
}

export type ProjectSessionPage<T> = {
  items: T[];
  hasMore: boolean;
  loading: boolean;
  loaded: boolean;
  query: string;
  error?: string;
};

type SessionPageRequest = {
  offset: number;
  limit: number;
  query: string | null;
  projectId?: string;
};

type RefreshOptions<T, P> = {
  recentLimit: number;
  getQuery: () => string;
  getPageSize: () => number;
  getCollapseOverrides: () => ProjectCollapseOverrides;
  getPages: () => Record<string, ProjectSessionPage<T>>;
  setPages: (
    update: (
      pages: Record<string, ProjectSessionPage<T>>,
    ) => Record<string, ProjectSessionPage<T>>,
  ) => void;
  setSessions: (sessions: T[]) => void;
  setProjects: (projects: P[]) => void;
  setLoading: (loading: boolean) => void;
  setError: (error: string | null) => void;
  errorMessage: (error: unknown) => string;
  listSessions: (
    request: SessionPageRequest,
  ) => Promise<{ items: T[]; hasMore: boolean }>;
  listProjects: () => Promise<P[]>;
};

export function shouldRefreshHomeSessions(entityKind: string): boolean {
  return [
    "session",
    "session_list",
    "sessionList",
    "model",
    "settings",
  ].includes(entityKind);
}

// A single controller owns both full refreshes and lazy project pages. All
// readers use current state, including when called by a mount-time listener.
export function createHomeSessionRefresh<
  T extends { id: string },
  P extends HomeProject,
>(options: RefreshOptions<T, P>) {
  let refreshRequest = 0;
  const projectRequests = new Map<string, number>();
  const query = () => options.getQuery().trim();

  function invalidate() {
    refreshRequest += 1;
    for (const [projectId, request] of projectRequests) {
      projectRequests.set(projectId, request + 1);
    }
    // Collapsed groups must reload when reopened, and cancelled requests must
    // release their loading guard. Keep visible rows until replacement arrives.
    options.setPages((pages) =>
      Object.fromEntries(
        Object.entries(pages).map(([id, page]) => [
          id,
          {
            ...page,
            loaded: false,
            loading: false,
          },
        ]),
      ),
    );
  }

  async function loadProjectPage(
    projectId: string,
    offset: number,
    limit: number,
    normalizedQuery: string,
  ) {
    const requestId = (projectRequests.get(projectId) ?? 0) + 1;
    projectRequests.set(projectId, requestId);
    const ownsRequest = () =>
      projectRequests.get(projectId) === requestId &&
      query() === normalizedQuery;
    options.setPages((pages) => ({
      ...pages,
      [projectId]: {
        items:
          pages[projectId]?.query === normalizedQuery
            ? pages[projectId].items
            : [],
        hasMore: pages[projectId]?.hasMore ?? false,
        loading: true,
        loaded: false,
        query: normalizedQuery,
      },
    }));
    try {
      const page = await options.listSessions({
        offset,
        limit,
        query: normalizedQuery || null,
        projectId,
      });
      if (!ownsRequest()) {
        return;
      }
      options.setPages((pages) => ({
        ...pages,
        [projectId]: {
          items:
            offset === 0
              ? page.items
              : appendUniqueById(pages[projectId]?.items ?? [], page.items),
          hasMore: page.hasMore,
          loading: false,
          loaded: true,
          query: normalizedQuery,
        },
      }));
    } catch (caught) {
      if (!ownsRequest()) {
        return;
      }
      options.setPages((pages) => ({
        ...pages,
        [projectId]: {
          items: pages[projectId]?.items ?? [],
          hasMore: false,
          loading: false,
          loaded: false,
          query: normalizedQuery,
          error: options.errorMessage(caught),
        },
      }));
    }
  }

  async function refresh(): Promise<void> {
    invalidate();
    const requestId = refreshRequest;
    const normalizedQuery = query();
    options.setLoading(true);
    options.setError(null);
    try {
      const [recentPage, projectRows] = await Promise.all([
        options.listSessions({
          offset: 0,
          limit: options.recentLimit,
          query: normalizedQuery || null,
        }),
        options.listProjects(),
      ]);
      if (requestId !== refreshRequest || query() !== normalizedQuery) {
        return;
      }
      const projects = sortHomeProjects(projectRows);
      options.setSessions(recentPage.items);
      options.setProjects(projects);
      await Promise.all(
        projects
          .filter(
            (project) =>
              !projectIsCollapsed(project, options.getCollapseOverrides()),
          )
          .map((project) => {
            const previous = options.getPages()[project.id];
            const limit = Math.max(
              options.getPageSize(),
              previous?.query === normalizedQuery ? previous.items.length : 0,
            );
            return loadProjectPage(project.id, 0, limit, normalizedQuery);
          }),
      );
    } catch (caught) {
      if (requestId === refreshRequest) {
        options.setError(options.errorMessage(caught));
      }
    } finally {
      if (requestId === refreshRequest) {
        options.setLoading(false);
      }
    }
  }

  async function loadMore(projectId: string, reset = false): Promise<void> {
    const current = options.getPages()[projectId];
    const normalizedQuery = query();
    if (
      current?.loading ||
      (!reset &&
        current?.loaded &&
        current.query === normalizedQuery &&
        !current.hasMore)
    ) {
      return;
    }
    const offset =
      reset || !current?.loaded || current.query !== normalizedQuery
        ? 0
        : current.items.length;
    await loadProjectPage(
      projectId,
      offset,
      options.getPageSize(),
      normalizedQuery,
    );
  }

  return { refresh, loadMore, invalidate };
}
