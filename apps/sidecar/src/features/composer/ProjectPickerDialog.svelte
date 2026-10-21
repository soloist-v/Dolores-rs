<script lang="ts">
  import { focusElement } from "../../lib/dom";
  import { dialogFocus } from "../../lib/dom";
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { ProjectContext } from "../../api/contracts/composer";
  import type { ProjectSummary } from "../../api/contracts/sessions";
  import type { AddProjectDraft } from "../../api/contracts/composer";
  import { errorMessage } from "../../lib/format";
  import { projectContextFromProject } from "../../app/homeProjects";

  import { movePickerActiveIndex } from "./utils";
  import { ArrowLeft } from "@lucide/svelte";
  import ProjectFolderIcon from "../sessions/ProjectFolderIcon.svelte";
  import { X } from "@lucide/svelte";
  import { Plus } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { Check } from "@lucide/svelte";
  import ProjectDraftForm from "./ProjectDraftForm.svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { elementRef } from "../../lib/dom";
  import type { KeyboardEventFor } from "../../lib/dom";
  import { onMount } from "svelte";
  import { api } from "../../api/operations";

  let {
    current,
    onCancel,
    onSelect,
  }: {
    current: ProjectContext | null;
    onCancel: () => void;
    onSelect: (project: ProjectContext) => void;
  } = $props();

  let mode = $state<"list" | "draft">("list");
  const setMode = (update: StateUpdate<typeof mode>) => {
    mode = applyStateUpdate(mode, update);
  };

  let projects = $state<ProjectSummary[]>([]);
  const setProjects = (update: StateUpdate<typeof projects>) => {
    projects = applyStateUpdate(projects, update);
  };

  let query = $state("");
  const setQuery = (update: StateUpdate<typeof query>) => {
    query = applyStateUpdate(query, update);
  };

  let loading = $state(true);
  const setLoading = (update: StateUpdate<typeof loading>) => {
    loading = applyStateUpdate(loading, update);
  };

  let loadError = $state("");
  const setLoadError = (update: StateUpdate<typeof loadError>) => {
    loadError = applyStateUpdate(loadError, update);
  };

  let draft = $state<AddProjectDraft>({ name: "", path: "" });
  const setDraft = (update: StateUpdate<typeof draft>) => {
    draft = applyStateUpdate(draft, update);
  };

  let creatingProject = $state(false);
  const setCreatingProject = (update: StateUpdate<typeof creatingProject>) => {
    creatingProject = applyStateUpdate(creatingProject, update);
  };

  let createError = $state("");
  const setCreateError = (update: StateUpdate<typeof createError>) => {
    createError = applyStateUpdate(createError, update);
  };

  let activeProjectIndex = $state(0);
  const setActiveProjectIndex = (
    update: StateUpdate<typeof activeProjectIndex>,
  ) => {
    activeProjectIndex = applyStateUpdate(activeProjectIndex, update);
  };

  let projectOptionRefs: { current: Record<string, HTMLButtonElement | null> } =
    { current: {} };

  onMount(() => {
    let cancelled = false;
    void api
      .listProjects()
      .then((items) => {
        if (!cancelled) {
          setProjects(items);
        }
      })
      .catch((caught) => {
        if (!cancelled) {
          setLoadError(errorMessage(caught));
        }
      })
      .finally(() => {
        if (!cancelled) {
          setLoading(false);
        }
      });
    return () => {
      cancelled = true;
    };
  });

  watch(
    () => [creatingProject, mode, onCancel],
    () => {
      function closeOnEscape(event: globalThis.KeyboardEvent) {
        if (event.key !== "Escape") {
          return;
        }
        if (creatingProject) {
          return;
        }
        if (mode === "draft") {
          returnToProjectList();
        } else {
          onCancel();
        }
      }
      window.addEventListener("keydown", closeOnEscape);
      return () => window.removeEventListener("keydown", closeOnEscape);
    },
  );

  function beginProjectDraft() {
    setDraft({ name: "", path: "" });
    setCreateError("");
    setMode("draft");
  }

  function returnToProjectList() {
    if (creatingProject) {
      return;
    }
    setCreateError("");
    setMode("list");
  }

  async function createAndSelectProject() {
    setCreatingProject(true);
    setCreateError("");
    try {
      const project = await api.createProject({
        request: { name: draft.name.trim(), rootPath: draft.path.trim() },
      });
      onSelect(projectContextFromProject(project));
    } catch (caught) {
      setCreateError(errorMessage(caught));
    } finally {
      setCreatingProject(false);
    }
  }

  let normalizedQuery = $derived(query.trim().toLocaleLowerCase());

  const visibleProjects = $derived.by(() =>
    projects.filter((project) => {
      if (!normalizedQuery) {
        return true;
      }
      return `${project.name}\n${project.rootPath ?? ""}`
        .toLocaleLowerCase()
        .includes(normalizedQuery);
    }),
  );

  watch(
    () => [visibleProjects],
    () => {
      setActiveProjectIndex((current) =>
        visibleProjects.length === 0
          ? 0
          : Math.min(current, visibleProjects.length - 1),
      );
    },
  );

  watch(
    () => [activeProjectIndex, visibleProjects],
    () => {
      const activeProject = visibleProjects[activeProjectIndex];
      if (activeProject) {
        projectOptionRefs.current[activeProject.id]?.scrollIntoView({
          block: "nearest",
        });
      }
    },
  );

  function handleProjectSearchKeyDown(
    event: KeyboardEventFor<HTMLInputElement>,
  ) {
    if (event.isComposing || visibleProjects.length === 0) {
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const direction = event.key === "ArrowDown" ? 1 : -1;
      setActiveProjectIndex((current) =>
        movePickerActiveIndex(current, visibleProjects.length, direction),
      );
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      const project =
        visibleProjects[
          Math.min(activeProjectIndex, visibleProjects.length - 1)
        ];
      onSelect(projectContextFromProject(project));
    }
  }
</script>

<div
  class="startup-progress-overlay fixed inset-0 z-[60] grid place-items-center p-4"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  aria-labelledby="project-picker-title"
  onmousedown={() => {
    if (!creatingProject) {
      onCancel();
    }
  }}
>
  <div
    role="presentation"
    class="startup-progress-dialog flex max-h-[min(78vh,38rem)] w-full max-w-lg flex-col overflow-hidden rounded-xl border shadow-2xl"
    onmousedown={(event) => event.stopPropagation()}
  >
    <div
      class="flex min-h-14 items-center gap-3 border-b border-zinc-800 px-4 py-3"
    >
      {#if mode === "draft"}<button
          type="button"
          class="grid size-8 shrink-0 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200"
          title="Back"
          aria-label="Back to projects"
          disabled={creatingProject}
          onclick={returnToProjectList}
        >
          <ArrowLeft size={15} aria-hidden="true"></ArrowLeft>
        </button>{:else}<span
          class="grid size-8 shrink-0 place-items-center rounded-lg bg-zinc-900 text-zinc-400"
        >
          <ProjectFolderIcon></ProjectFolderIcon>
        </span>{/if}

      <div
        id="project-picker-title"
        class="min-w-0 flex-1 text-sm font-medium text-zinc-100"
      >
        {#if mode === "draft"}{"New project"}{:else}{"Projects"}{/if}
      </div>

      <button
        type="button"
        class="grid size-8 place-items-center rounded text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200"
        title="Close"
        aria-label="Close"
        disabled={creatingProject}
        onclick={onCancel}
      >
        <X size={14} aria-hidden="true"></X>
      </button>
    </div>

    {#if mode === "list"}
      <div class="border-b border-zinc-800 p-3">
        <input
          use:focusElement
          class="h-9 w-full rounded-lg border border-zinc-800 bg-zinc-950 px-3 text-xs text-zinc-300 outline-none focus:border-sky-500"
          placeholder="Search projects"
          value={query}
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={mode === "list"}
          aria-controls="project-picker-results"
          aria-activedescendant={visibleProjects[activeProjectIndex]
            ? `project-picker-option-${visibleProjects[activeProjectIndex].id}`
            : undefined}
          oninput={(event) => {
            setQuery(event.currentTarget.value);
            setActiveProjectIndex(0);
          }}
          onkeydown={handleProjectSearchKeyDown}
        />
      </div>

      <div class="min-h-0 flex-1 overflow-y-auto p-2">
        <button
          type="button"
          class="mb-1 flex w-full items-center gap-3 rounded-md px-2 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"
          onclick={beginProjectDraft}
        >
          <span
            class="grid size-8 shrink-0 place-items-center rounded-md bg-zinc-900 text-zinc-400"
          >
            <Plus size={15} aria-hidden="true"></Plus>
          </span>

          <span class="font-medium">New project</span>
        </button>

        <div
          id="project-picker-results"
          role="listbox"
          tabindex="-1"
          aria-label="Projects"
        >
          {#if loading}<div class="grid place-items-center py-10 text-zinc-500">
              <LoaderCircle size={18} class="animate-spin"></LoaderCircle>
            </div>{:else}{#if loadError}<div
                class="px-2 py-8 text-center text-xs text-red-300"
              >
                {loadError}
              </div>{:else}{#each visibleProjects as project, index (project.id)}{@const selected =
                  current?.kind === "existing" &&
                  current.projectId === project.id}
                {@const active = index === activeProjectIndex}
                <button
                  id={`project-picker-option-${project.id}`}
                  use:elementRef={(element) => {
                    projectOptionRefs.current[project.id] = element;
                  }}
                  type="button"
                  class={active
                    ? "flex w-full items-center gap-3 rounded-md bg-sky-500/10 px-2 py-2 text-left text-xs text-sky-100"
                    : selected
                      ? "flex w-full items-center gap-3 rounded-md bg-zinc-800/70 px-2 py-2 text-left text-xs text-sky-100"
                      : "flex w-full items-center gap-3 rounded-md px-2 py-2 text-left text-xs text-zinc-300 hover:bg-zinc-800"}
                  role="option"
                  aria-selected={active}
                  onmouseenter={() => setActiveProjectIndex(index)}
                  onclick={() => onSelect(projectContextFromProject(project))}
                >
                  <span
                    class="grid size-8 shrink-0 place-items-center rounded-md bg-zinc-900 text-zinc-400"
                  >
                    <ProjectFolderIcon></ProjectFolderIcon>
                  </span>

                  <span class="min-w-0 flex-1">
                    <span class="block truncate font-medium"
                      >{project.name}</span
                    >

                    <span
                      class="mt-0.5 block truncate text-[10px] text-zinc-500"
                    >
                      {project.rootPath || "Managed workspace"}
                    </span>
                  </span>

                  {#if selected}<Check
                      size={14}
                      class="shrink-0"
                      aria-hidden="true"
                    ></Check>{/if}
                </button>{/each}{/if}{/if}

          {#if !loading && !loadError && visibleProjects.length === 0}<div
              class="px-2 py-8 text-center text-xs text-zinc-500"
            >
              No matching projects
            </div>{/if}
        </div>
      </div>
    {:else}<ProjectDraftForm
        {draft}
        error={createError}
        saving={creatingProject}
        onCancel={returnToProjectList}
        onChange={setDraft}
        onConfirm={() => void createAndSelectProject()}
      ></ProjectDraftForm>{/if}
  </div>
</div>
