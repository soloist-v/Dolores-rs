<script lang="ts">
  import { untrack } from "svelte";

  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ProjectSummary } from "../../api/contracts/sessions";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import type { ProjectCollapseOverrides } from "../../app/homeProjects";
  import type { ProjectSessionState } from "../../api/contracts/sessions";
  import { Home } from "@lucide/svelte";
  import HomeListStatus from "./HomeListStatus.svelte";
  import { projectIsCollapsed } from "../../app/homeProjects";
  import ProjectFolderIcon from "./ProjectFolderIcon.svelte";
  import { Plus } from "@lucide/svelte";
  import SessionCard from "./SessionCard.svelte";
  import ProjectLoadMoreSentinel from "./ProjectLoadMoreSentinel.svelte";
  import type { MouseEventFor } from "../../lib/dom";

  let {
    addSessionContext,
    chooseProjectWorkspace,
    loadMoreProjectSessions,
    loading,
    loadingProjects,
    onSessionContextMenu,
    projectCollapseOverrides,
    projectSessions,
    projects,
    query,
    recentSessions,
    setQuery,
    toggleProject,
    openSession,
    openSessionInNewWindow,
    dragSessionInNewWindow,
  }: {
    addSessionContext: (
      project: ProjectSummary,
      session: SessionSummary,
    ) => void;
    chooseProjectWorkspace: (project: ProjectSummary) => void;
    loadMoreProjectSessions: (projectId: string) => void;
    loading: boolean;
    loadingProjects: boolean;
    onSessionContextMenu: (
      event: MouseEventFor,
      session: SessionSummary,
    ) => void;
    projectCollapseOverrides: ProjectCollapseOverrides;
    projectSessions: Record<string, ProjectSessionState>;
    projects: ProjectSummary[];
    query: string;
    recentSessions: SessionSummary[];
    setQuery: (value: string) => void;
    toggleProject: (project: ProjectSummary) => void;
    openSession: (session: SessionSummary) => void;
    openSessionInNewWindow: (session: SessionSummary) => void;
    dragSessionInNewWindow: (session: SessionSummary) => Promise<boolean>;
  } = $props();

  let listMode = $state<"projects" | "sessions">(untrack(() => "projects"));
  const setListMode = (update: StateUpdate<typeof listMode>) => {
    listMode = applyStateUpdate(listMode, update);
  };
</script>

<section class="flex min-h-0 flex-1 flex-col overflow-hidden">
  <div class="home-list-controls shrink-0 px-3 pb-2 pt-2">
    <label class="sr-only" for="session-search">Search sessions</label>

    <input
      id="session-search"
      class="h-9 w-full rounded border border-zinc-800 bg-zinc-900 px-3 text-sm outline-none placeholder:text-zinc-500 focus:border-sky-500"
      placeholder="Search sessions"
      value={query}
      oninput={(event) => setQuery(event.currentTarget.value)}
    />

    <div class="home-list-switcher" role="tablist" aria-label="Home list view">
      <button
        type="button"
        role="tab"
        class={`home-list-switcher-button ${listMode === "projects" ? "is-active" : ""}`}
        aria-selected={listMode === "projects"}
        aria-controls="home-project-list"
        onclick={() => setListMode("projects")}>Projects</button
      >

      <button
        type="button"
        role="tab"
        class={`home-list-switcher-button ${listMode === "sessions" ? "is-active" : ""}`}
        aria-selected={listMode === "sessions"}
        aria-controls="home-session-list"
        onclick={() => setListMode("sessions")}>Sessions</button
      >
    </div>
  </div>

  <div class="min-h-0 flex-1 overflow-auto px-2 pb-4 pt-1">
    {#if listMode === "projects"}<div
        id="home-project-list"
        role="tabpanel"
        aria-label="Projects"
      >
        {#if loadingProjects && projects.length === 0}<HomeListStatus
            text="Loading projects..."
            loading
          ></HomeListStatus>{:else}{#if projects.length > 0}<div
              class="space-y-1"
            >
              {#each projects as project (project.id)}{@const collapsed =
                  projectIsCollapsed(project, projectCollapseOverrides)}
                {@const page = projectSessions[project.id]}
                <div class="rounded-md">
                  <div
                    class="group flex min-h-9 items-center gap-1 rounded-md px-1 hover:bg-zinc-900/60"
                  >
                    <button
                      type="button"
                      class="flex min-w-0 flex-1 items-center gap-2 rounded px-1 py-1.5 text-left text-xs text-zinc-300"
                      aria-expanded={!collapsed}
                      onclick={() => toggleProject(project)}
                    >
                      <ProjectFolderIcon expanded={!collapsed}
                      ></ProjectFolderIcon>

                      <span class="truncate font-medium">{project.name}</span>
                    </button>

                    <button
                      type="button"
                      class="grid size-7 shrink-0 place-items-center rounded text-zinc-500 opacity-70 hover:bg-zinc-800 hover:text-zinc-200 group-hover:opacity-100 focus:opacity-100"
                      title="Choose session directory"
                      aria-label={`Choose a session directory for ${project.name}`}
                      onclick={() => chooseProjectWorkspace(project)}
                    >
                      <Plus size={14} aria-hidden="true"></Plus>
                    </button>
                  </div>

                  {#if !collapsed}<div class="project-session-list">
                      {#if page?.items.length}<div class="space-y-0.5">
                          {#each page.items as session (session.id)}<SessionCard
                              nested
                              addToContext={() =>
                                addSessionContext(project, session)}
                              onContextMenu={onSessionContextMenu}
                              {session}
                              {openSession}
                              {openSessionInNewWindow}
                              {dragSessionInNewWindow}
                            ></SessionCard>{/each}
                        </div>{:else}{#if page?.loading}<HomeListStatus
                            text="Loading sessions..."
                            loading

                          ></HomeListStatus>{:else}{#if page?.error}<HomeListStatus
                              text={page.error}
                            ></HomeListStatus>{:else}<HomeListStatus
                              text={query.trim()
                                ? "No matching sessions"
                                : "No sessions"}
                            ></HomeListStatus>{/if}{/if}{/if}

                      {#if page?.hasMore}<ProjectLoadMoreSentinel
                          loading={page.loading}
                          onVisible={() => loadMoreProjectSessions(project.id)}
                        ></ProjectLoadMoreSentinel>{/if}
                    </div>{/if}
                </div>{/each}
            </div>{:else}<HomeListStatus text="No projects"
            ></HomeListStatus>{/if}{/if}
      </div>{:else}<div
        id="home-session-list"
        role="tabpanel"
        aria-label="Sessions"
      >
        {#if loading && recentSessions.length === 0}<HomeListStatus
            text="Loading sessions..."
            loading
          ></HomeListStatus>{:else}{#if recentSessions.length > 0}<div
              class="space-y-0.5"
            >
              {#each recentSessions as session (session.id)}<SessionCard
                  onContextMenu={onSessionContextMenu}
                  {session}
                  {openSession}
                  {openSessionInNewWindow}
                  {dragSessionInNewWindow}
                ></SessionCard>{/each}
            </div>{:else}<HomeListStatus
              text={query.trim() ? "No matching sessions" : "No sessions yet"}
            ></HomeListStatus>{/if}{/if}
      </div>{/if}
  </div>
</section>
